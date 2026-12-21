//! Starting a Kubernetes devnet over (`deploy/k8s/start-devnet-over.sh`), run here against
//! stand-ins for `kubectl` and `docker` that record how they were called: the script names the
//! cluster in every call, changes nothing before the operator confirms or with `--dry-run`,
//! makes the mining Secret without its password on a command line, deletes only after the
//! image is pushed, and names the step that failed. No cluster is involved.

#![expect(
    clippy::unwrap_used,
    reason = "a helper of a flow test fails the test by panicking"
)]

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};

/// Stands in for `kubectl`. It appends its arguments to `$STUB_DIR/calls`, answers the reads
/// the script makes from `STUB_*` variables, and keeps the files a Secret is made from.
const KUBECTL_STUB: &str = r##"#!/usr/bin/env bash
set -euo pipefail
echo "kubectl $*" >>"$STUB_DIR/calls"
if [ "$1" = kustomize ] && [ -n "${STUB_RENDERS_ANOTHER_IMAGE:-}" ]; then
    echo "        image: spq-devnet:latest"
    exit 0
fi
if [ "$1" = kustomize ]; then
    # The images the kustomization of the directory names, as rendered manifests show them.
    awk '/newName:/ { gsub(/"/, "", $2); name = $2 }
         /newTag:/ { gsub(/"/, "", $2); print "        image: " name ":" $2 }' \
        "$2/kustomization.yaml"
    exit 0
fi
if [ "$1 $2" = "config get-contexts" ]; then
    exit 0
fi
[ "$1" = --context ] && [ "$3" = --namespace ] || { echo "the cluster is not named: $*" >&2; exit 1; }
shift 4
case "$1 $2" in
    "get namespace") echo "namespace/$3" ;;
    "get statefulset") printf '%s' "${STUB_IMAGE_NOW:-}" ;;
    "get secret") [ -z "${STUB_SECRET_EXISTS:-}" ] || echo "secret/spq-mining" ;;
    "get -k") printf 'configmap/spq-network\nstatefulset.apps/producer\n' ;;
    "get statefulset/wallet")
        [ -z "${STUB_RENAMED_LEFT:-}" ] || printf 'service/wallet\nstatefulset.apps/wallet\n'
        # An object that is there only from the second time they are listed.
        if [ -n "${STUB_A_RENAMED_OBJECT_APPEARS:-}" ] && [ -e "$STUB_DIR/renamed-listed" ]; then
            echo "statefulset.apps/wallet"
        fi
        touch "$STUB_DIR/renamed-listed"
        ;;
    "get persistentvolumeclaim")
        case "$4" in
            app=spq-prover) echo "persistentvolumeclaim/data-prover-0" ;;
            *)
                printf 'persistentvolumeclaim/data-producer-0\npersistentvolumeclaim/data-tx-simulator-0\n'
                # A claim that is there only from the second time the claims are listed.
                if [ -n "${STUB_A_VOLUME_APPEARS:-}" ] && [ -e "$STUB_DIR/volumes-listed" ]; then
                    echo "persistentvolumeclaim/data-producer-3"
                fi
                touch "$STUB_DIR/volumes-listed"
                ;;
        esac
        ;;
    "get pods") echo "tx-simulator-0   0/1   CrashLoopBackOff" ;;
    "get --request-timeout="*)
        reads=$(cat "$STUB_DIR/reads" 2>/dev/null || echo 0)
        echo $((reads + 1)) >"$STUB_DIR/reads"
        [ -z "${STUB_CHAIN_STUCK:-}" ] || reads=0
        echo "# TYPE spq_chain_height gauge"
        echo "spq_chain_height $((${STUB_FIRST_HEIGHT:-0} + reads))"
        ;;
    "create secret")
        for word in "$@"; do
            case "$word" in
                --from-file=*)
                    file=${word#--from-file=}
                    cp "$file" "$STUB_DIR/secret-$(basename "$file")"
                    ls -l "$file" | cut -c1-10 >>"$STUB_DIR/secret-modes"
                    ;;
            esac
        done
        ;;
    "rollout status")
        if [ "$3" = "statefulset/${STUB_NOT_READY:-}" ]; then
            echo "error: timed out waiting for the condition" >&2
            exit 1
        fi
        ;;
    "delete -k" | "delete persistentvolumeclaim/"* | "delete service/wallet" | "apply -k") ;;
    *) echo "the stand-in for kubectl has no answer to: $*" >&2; exit 1 ;;
esac
"##;

/// Stands in for `docker`: it records its arguments, and its `push` fails when asked to.
const DOCKER_STUB: &str = r#"#!/usr/bin/env bash
echo "docker $*" >>"$STUB_DIR/calls"
if [ "$1" = push ] && [ -n "${STUB_PUSH_FAILS:-}" ]; then
    echo "denied: no access to the registry" >&2
    exit 1
fi
"#;

/// Stands in for `git`: the commit is `COMMIT`, and the tree has changes when asked to.
const GIT_STUB: &str = r#"#!/usr/bin/env bash
case "$*" in
    *"rev-parse --short HEAD") echo abc1234 ;;
    *"status --porcelain") [ -z "${STUB_TREE_HAS_CHANGES:-}" ] || echo " M Cargo.toml" ;;
    *) echo "the stand-in for git has no answer to: $*" >&2; exit 1 ;;
esac
"#;
const COMMIT: &str = "abc1234";

/// Stands in for `sleep`, so a test does not wait between two reads of the height.
const SLEEP_STUB: &str = "#!/usr/bin/env bash\n";

const CONTEXT: &str = "test-context";
const NAMESPACE: &str = "test-namespace";
const REGISTRY: &str = "registry.test:5000/team";
/// What every call on the cluster starts with.
const HERE: &str = "kubectl --context test-context --namespace test-namespace";
const COPY: &str = "<copy of deploy/k8s>";

fn repository_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// One run of the script.
struct Run {
    exit_code: i32,
    stdout: String,
    stderr: String,
    /// The calls of `kubectl` and `docker`, in order, each as its command line. The temporary
    /// copy of `deploy/k8s` reads `<copy of deploy/k8s>`, a timeout `--timeout=<left>`, and
    /// the directory of the Secret's files `<private directory>`.
    calls: Vec<String>,
    stub_dir: tempfile::TempDir,
}

impl Run {
    /// The calls that change something: every one but a read (`get`, `rollout status`,
    /// `kubectl config get-contexts`, `kubectl kustomize`).
    fn changes(&self) -> Vec<&str> {
        self.calls
            .iter()
            .map(String::as_str)
            .filter(|call| {
                let words: Vec<&str> = call
                    .strip_prefix(HERE)
                    .unwrap_or(call)
                    .split_whitespace()
                    .collect();
                !matches!(
                    words.as_slice(),
                    ["get", ..]
                        | ["rollout", "status", ..]
                        | ["kubectl", "config", "get-contexts", ..]
                        | ["kubectl", "kustomize", ..]
                )
            })
            .collect()
    }

    /// The lines of standard output that say what `--dry-run` would run.
    fn would_run(&self) -> Vec<&str> {
        self.stdout
            .lines()
            .filter(|line| line.starts_with("would "))
            .collect()
    }

    fn kept(&self, name: &str) -> String {
        fs::read_to_string(self.stub_dir.path().join(name)).unwrap()
    }
}

/// Runs the script with `args`, `typed` on its standard input, and `env` for the stand-ins.
fn start_over(args: &[&str], typed: &str, env: &[(&str, &str)]) -> Run {
    let stub_dir = tempfile::tempdir().unwrap();
    let bin_dir = stub_dir.path().join("bin");
    fs::create_dir(&bin_dir).unwrap();
    for (name, text) in [
        ("kubectl", KUBECTL_STUB),
        ("docker", DOCKER_STUB),
        ("git", GIT_STUB),
        ("sleep", SLEEP_STUB),
    ] {
        let path = bin_dir.join(name);
        fs::write(&path, text).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let tmp_dir = stub_dir.path().join("tmp");
    fs::create_dir(&tmp_dir).unwrap();
    let mut path = bin_dir.into_os_string();
    path.push(":");
    path.push(std::env::var_os("PATH").unwrap_or_default());

    let mut child = Process::new("bash")
        // By a relative path, as an operator at the repository root runs it.
        .arg("deploy/k8s/start-devnet-over.sh")
        .current_dir(repository_root())
        .args(args)
        .env_clear()
        .env("PATH", path)
        .env("STUB_DIR", stub_dir.path())
        // Where the script makes its temporary directory, so its paths are told from others.
        .env("TMPDIR", &tmp_dir)
        .envs(env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(typed.as_bytes())
        // A run that is refused exits without reading, and may have closed the pipe by now.
        .unwrap_or_default();
    let output = child.wait_with_output().unwrap();

    // Whatever the outcome, nothing of the run is left: no copy, no Secret's file.
    let left: Vec<_> = fs::read_dir(&tmp_dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(left, Vec::<PathBuf>::new());

    let calls = fs::read_to_string(stub_dir.path().join("calls")).unwrap_or_default();
    Run {
        exit_code: output.status.code().unwrap(),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
        calls: calls
            .lines()
            .map(|call| {
                call.split(' ')
                    .map(|word| named_word(word, &tmp_dir))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect(),
        stub_dir,
    }
}

/// `word` of a recorded call with what differs from run to run named: a timeout is
/// `--timeout=<left>`, and under `tmp_dir`, where the script makes its temporary directory, the
/// copy of `deploy/k8s` is `<copy of deploy/k8s>` and the directory of the Secret's files
/// `<private directory>`.
fn named_word(word: &str, tmp_dir: &Path) -> String {
    for timeout in ["--timeout=", "--request-timeout="] {
        if word.starts_with(timeout) {
            return format!("{timeout}<left>");
        }
    }
    let tmp_dir = tmp_dir.to_str().unwrap();
    let (option, path) = match word.strip_prefix("--from-file=") {
        Some(path) => ("--from-file=", path),
        None => ("", word),
    };
    // The script's directory is one random name under `tmp_dir`.
    let Some(in_work_dir) = path
        .strip_prefix(tmp_dir)
        .and_then(|rest| rest.strip_prefix('/'))
        .and_then(|rest| rest.split_once('/'))
        .map(|(_, in_work_dir)| in_work_dir)
    else {
        return word.to_string();
    };
    if let Some(file) = in_work_dir.strip_prefix("private/") {
        format!("{option}<private directory>/{file}")
    } else if let Some(rest) = in_work_dir.strip_prefix("k8s") {
        format!("{option}{COPY}{rest}")
    } else {
        word.to_string()
    }
}

/// A word as `--dry-run` prints it: quoted where it has a space.
fn shown(word: String) -> String {
    if word.contains(' ') {
        format!("'{word}'")
    } else {
        word
    }
}

fn named(extra: &[&'static str]) -> Vec<&'static str> {
    let mut args = vec![
        "--context",
        CONTEXT,
        "--namespace",
        NAMESPACE,
        "--registry",
        REGISTRY,
    ];
    args.extend_from_slice(extra);
    args
}

/// The calls that build and push the two images, the node's and the devnet tools', which
/// start [`changes_of_a_whole_run`].
const NUM_BUILD_CHANGES: usize = 4;

/// The changing calls of a whole run on a namespace without the Secret, in order.
fn changes_of_a_whole_run(tag: &str) -> Vec<String> {
    let root = repository_root();
    let root = root.display();
    let image = format!("{REGISTRY}/spq-devnet:{tag}");
    let tools_image = format!("{REGISTRY}/spq-devnet-tools:{tag}");
    let mut changes = vec![
        format!(
            "docker build --build-arg SPQ_NODE_COMMIT={COMMIT} --target node -t {image} {root}"
        ),
        format!("docker push {image}"),
        format!(
            "docker build --build-arg SPQ_NODE_COMMIT={COMMIT} --target devnet-tools -t {tools_image} {root}"
        ),
        format!("docker push {tools_image}"),
    ];
    changes.push(format!(
        "{HERE} create secret generic spq-mining --from-file=<private directory>/cookie --from-file=<private directory>/auth"
    ));
    changes.extend(deletion_and_apply());
    changes
}

fn deletion_and_apply() -> Vec<String> {
    vec![
        format!("{HERE} delete -k {COPY} --ignore-not-found --timeout=<left>"),
        format!(
            "{HERE} delete persistentvolumeclaim/data-producer-0 persistentvolumeclaim/data-tx-simulator-0 --ignore-not-found --timeout=<left>"
        ),
        format!("{HERE} apply -k {COPY}"),
    ]
}

#[test]
fn a_dry_run_prints_every_change_and_makes_none() {
    let run = start_over(&named(&["--dry-run", "--tag", "v1"]), "", &[]);
    assert_eq!(run.exit_code, 0, "{}", run.stderr);

    let root = shown(repository_root().display().to_string());
    let image = format!("{REGISTRY}/spq-devnet:v1");
    let tools_image = format!("{REGISTRY}/spq-devnet-tools:v1");
    let mut expected = vec![
        format!(
            "would run: docker build --build-arg SPQ_NODE_COMMIT={COMMIT} --target node -t {image} {root}"
        ),
        format!("would run: docker push {image}"),
        format!(
            "would run: docker build --build-arg SPQ_NODE_COMMIT={COMMIT} --target devnet-tools -t {tools_image} {root}"
        ),
        format!("would run: docker push {tools_image}"),
        format!(
            "would run: {HERE} create secret generic spq-mining --from-file=<private directory>/cookie --from-file=<private directory>/auth"
        ),
        format!("would run: {HERE} delete -k {COPY} --ignore-not-found --timeout=1200s"),
        format!(
            "would run: {HERE} delete persistentvolumeclaim/data-producer-0 persistentvolumeclaim/data-tx-simulator-0 --ignore-not-found --timeout=1200s"
        ),
        format!("would run: {HERE} apply -k {COPY}"),
    ];
    for workload in ["producer", "miner", "tx-simulator", "api"] {
        expected.push(format!(
            "would run: {HERE} rollout status statefulset/{workload} --timeout=1200s"
        ));
    }
    expected.push(format!(
        "would read: {HERE} get --raw /api/v1/namespaces/{NAMESPACE}/pods/api-0:9464/proxy/metrics, every 5 seconds, until spq_chain_height has grown by 3"
    ));
    assert_eq!(run.would_run(), expected);

    // What it read is shown, and nothing was changed.
    for line in [
        "context:    test-context",
        "namespace:  test-namespace",
        "image now:  none (no producer StatefulSet)",
        "    statefulset.apps/producer",
        "    persistentvolumeclaim/data-producer-0",
        "--dry-run: nothing was changed.",
    ] {
        assert!(
            run.stdout.lines().any(|shown| shown == line),
            "no line '{line}' in:\n{}",
            run.stdout
        );
    }
    assert_eq!(run.changes(), Vec::<&str>::new());
}

#[test]
fn a_dry_run_with_the_prover_and_a_platform_prints_their_changes_too() {
    let run = start_over(
        &named(&[
            "--dry-run",
            "--tag",
            "v1",
            "--with-prover",
            "--platform",
            "linux/amd64",
            "--blocks",
            "0",
            "--timeout-secs",
            "90",
        ]),
        "",
        &[
            ("STUB_SECRET_EXISTS", "1"),
            ("STUB_IMAGE_NOW", "old/spq-devnet:v0"),
        ],
    );
    assert_eq!(run.exit_code, 0, "{}", run.stderr);

    let root = shown(repository_root().display().to_string());
    let dockerfile = shown(format!("{}/prover/Dockerfile", repository_root().display()));
    let image = format!("{REGISTRY}/spq-devnet:v1");
    let tools_image = format!("{REGISTRY}/spq-devnet-tools:v1");
    let prover_image = format!("{REGISTRY}/spq-prover:v1");
    let mut expected = vec![
        format!(
            "would run: docker build --platform linux/amd64 --build-arg SPQ_NODE_COMMIT={COMMIT} --target node -t {image} {root}"
        ),
        format!("would run: docker push {image}"),
        format!(
            "would run: docker build --platform linux/amd64 --build-arg SPQ_NODE_COMMIT={COMMIT} --target devnet-tools -t {tools_image} {root}"
        ),
        format!("would run: docker push {tools_image}"),
        format!(
            "would run: docker build --platform linux/amd64 -f {dockerfile} -t {prover_image} {root}"
        ),
        format!("would run: docker push {prover_image}"),
        format!("would run: {HERE} delete -k {COPY}/prover --ignore-not-found --timeout=90s"),
        format!(
            "would run: {HERE} delete persistentvolumeclaim/data-prover-0 --ignore-not-found --timeout=90s"
        ),
        format!("would run: {HERE} delete -k {COPY} --ignore-not-found --timeout=90s"),
        format!(
            "would run: {HERE} delete persistentvolumeclaim/data-producer-0 persistentvolumeclaim/data-tx-simulator-0 --ignore-not-found --timeout=90s"
        ),
        format!("would run: {HERE} apply -k {COPY}"),
        format!("would run: {HERE} apply -k {COPY}/prover"),
    ];
    for workload in ["producer", "miner", "tx-simulator", "api", "prover"] {
        expected.push(format!(
            "would run: {HERE} rollout status statefulset/{workload} --timeout=90s"
        ));
    }
    assert_eq!(run.would_run(), expected);
    assert!(
        run.stdout.contains("image now:  old/spq-devnet:v0\n"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("Secret:     spq-mining exists and is kept\n"),
        "{}",
        run.stdout
    );
    assert_eq!(run.changes(), Vec::<&str>::new());
}

#[test]
fn a_context_or_a_namespace_that_is_not_named_is_refused_before_anything_runs() {
    let refusals: [(&[&str], &str); 15] = [
        (
            &["--namespace", NAMESPACE, "--registry", REGISTRY],
            "--context is required",
        ),
        (
            &["--context", CONTEXT, "--registry", REGISTRY],
            "--namespace is required",
        ),
        (
            &["--context", CONTEXT, "--namespace", NAMESPACE],
            "--registry is required",
        ),
        (
            &[
                "--context",
                "",
                "--namespace",
                NAMESPACE,
                "--registry",
                REGISTRY,
            ],
            "--context is required",
        ),
        (
            &[
                "--context",
                CONTEXT,
                "--namespace",
                "Not_A_Namespace",
                "--registry",
                REGISTRY,
            ],
            "is not a namespace name",
        ),
        (
            &[
                "--context",
                CONTEXT,
                "--namespace",
                NAMESPACE,
                "--registry",
                "https://registry.test/",
            ],
            "is not a registry path",
        ),
        (
            &[
                "--context",
                CONTEXT,
                "--namespace",
                NAMESPACE,
                "--registry",
                REGISTRY,
                "--blocks",
                "few",
            ],
            "--blocks takes a whole number",
        ),
        (
            &[
                "--context",
                CONTEXT,
                "--namespace",
                NAMESPACE,
                "--registry",
                REGISTRY,
                "--blocks",
                "08",
            ],
            "--blocks takes a whole number below 1000000, without a leading zero",
        ),
        (
            &[
                "--context",
                CONTEXT,
                "--namespace",
                NAMESPACE,
                "--registry",
                REGISTRY,
                "--blocks",
                "010",
            ],
            "--blocks takes a whole number below 1000000, without a leading zero",
        ),
        (
            &[
                "--context",
                CONTEXT,
                "--namespace",
                NAMESPACE,
                "--registry",
                REGISTRY,
                "--force",
            ],
            "unknown argument '--force'",
        ),
        (
            &["--context", CONTEXT, "--namespace"],
            "--namespace needs a value",
        ),
        (
            &[
                "--context",
                CONTEXT,
                "--namespace",
                NAMESPACE,
                "--registry",
                REGISTRY,
                "--blocks",
                "1000000",
            ],
            "--blocks takes a whole number below 1000000",
        ),
        (
            &[
                "--context",
                CONTEXT,
                "--namespace",
                NAMESPACE,
                "--registry",
                REGISTRY,
                "--timeout-secs",
                "0",
            ],
            "--timeout-secs takes a whole number of seconds from 1 to 999999",
        ),
        (
            &[
                "--context",
                CONTEXT,
                "--namespace",
                NAMESPACE,
                "--registry",
                REGISTRY,
                "--timeout-secs",
                "soon",
            ],
            "--timeout-secs takes a whole number of seconds from 1 to 999999",
        ),
        (
            &[
                "--context",
                CONTEXT,
                "--namespace",
                NAMESPACE,
                "--registry",
                REGISTRY,
                "--timeout-secs",
                "1000000",
            ],
            "--timeout-secs takes a whole number of seconds from 1 to 999999",
        ),
    ];
    for (args, reason) in refusals {
        let run = start_over(args, NAMESPACE, &[]);
        assert_eq!(run.exit_code, 2, "{args:?}: {}", run.stderr);
        assert!(
            run.stderr.starts_with("refused: "),
            "{args:?}: {}",
            run.stderr
        );
        assert!(run.stderr.contains(reason), "{args:?}: {}", run.stderr);
        assert_eq!(run.calls, Vec::<String>::new(), "{args:?}");
    }
}

#[test]
fn nothing_changes_unless_the_operator_types_the_namespace() {
    for typed in ["", "\n", "yes\n", "test-namespace-2\n", "test-context\n"] {
        let run = start_over(&named(&[]), typed, &[]);
        assert_eq!(run.exit_code, 1, "typed {typed:?}: {}", run.stderr);
        assert!(
            run.stderr.contains("nothing was changed"),
            "typed {typed:?}: {}",
            run.stderr
        );
        assert_eq!(run.changes(), Vec::<&str>::new(), "typed {typed:?}");
    }
}

#[test]
fn typing_the_namespace_starts_over_in_order_and_waits_for_the_chain() {
    let kustomization = repository_root().join("deploy/k8s/kustomization.yaml");
    let kustomization_before = fs::read_to_string(&kustomization).unwrap();

    let run = start_over(
        &named(&["--tag", "v1"]),
        "test-namespace\n",
        &[("STUB_FIRST_HEIGHT", "4")],
    );
    assert_eq!(run.exit_code, 0, "{}", run.stderr);

    // The image is pushed before anything is deleted, and applied after the volumes are gone.
    assert_eq!(run.changes(), changes_of_a_whole_run("v1"));

    // Then every workload is waited for, and the height is read until it has grown by 3.
    let after_apply: Vec<&str> = run
        .calls
        .iter()
        .skip_while(|call| !call.contains(" apply -k "))
        .skip(1)
        .map(String::as_str)
        .collect();
    let read = format!(
        "{HERE} get --request-timeout=<left> --raw /api/v1/namespaces/{NAMESPACE}/pods/api-0:9464/proxy/metrics"
    );
    let mut expected: Vec<String> = ["producer", "miner", "tx-simulator", "api"]
        .iter()
        .map(|workload| format!("{HERE} rollout status statefulset/{workload} --timeout=<left>"))
        .collect();
    expected.extend(std::iter::repeat_n(read, 4));
    assert_eq!(after_apply, expected);
    assert!(
        run.stdout.contains("the chain is at height 7, from 4\n"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.ends_with(&format!(
            "done: {NAMESPACE} runs {REGISTRY}/spq-devnet:v1 and {REGISTRY}/spq-devnet-tools:v1 on a new chain.\n"
        )),
        "{}",
        run.stdout
    );

    // The image was named in a copy: the checkout's kustomization is as it was.
    assert_eq!(
        fs::read_to_string(&kustomization).unwrap(),
        kustomization_before
    );
}

#[test]
fn the_secret_is_made_from_private_files_and_its_password_is_on_no_command_line() {
    let run = start_over(&named(&["--yes"]), "", &[]);
    assert_eq!(run.exit_code, 0, "{}", run.stderr);

    let cookie = run.kept("secret-cookie");
    let auth = run.kept("secret-auth");
    let password = cookie.strip_prefix("miner:").unwrap();
    let (salt, hash) = auth
        .strip_prefix("miner:")
        .unwrap()
        .split_once('$')
        .unwrap();
    let is_hex = |text: &str, len: usize| {
        text.len() == len
            && text
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    };
    assert!(is_hex(password, 64), "{}", password.len());
    assert!(is_hex(salt, 32), "{salt}");
    assert!(is_hex(hash, 64), "{hash}");
    // Only their owner reads the two files.
    assert_eq!(run.kept("secret-modes"), "-rw-------\n-rw-------\n");

    // The entry is what the producers check a password against (`rpcauth`): the HMAC-SHA256 of
    // the password under the salt.
    let mut openssl = Process::new("openssl")
        .args(["dgst", "-sha256", "-hmac", salt, "-r"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    openssl
        .stdin
        .take()
        .unwrap()
        .write_all(password.as_bytes())
        .unwrap();
    let digest = String::from_utf8(openssl.wait_with_output().unwrap().stdout).unwrap();
    assert_eq!(digest.split(' ').next().unwrap(), hash);

    for shown in [&run.stdout, &run.stderr, &run.calls.join("\n")] {
        assert!(!shown.contains(password), "the password was shown");
        assert!(!shown.contains(hash), "the password's hash was shown");
    }
}

#[test]
fn a_secret_the_namespace_has_is_kept() {
    let run = start_over(
        &named(&["--yes", "--tag", "v1", "--blocks", "0"]),
        "",
        &[("STUB_SECRET_EXISTS", "1")],
    );
    assert_eq!(run.exit_code, 0, "{}", run.stderr);
    let mut expected = changes_of_a_whole_run("v1");
    expected.retain(|call| !call.contains("create secret"));
    assert_eq!(run.changes(), expected);
    assert!(
        !run.calls.iter().any(|call| call.contains("--raw")),
        "{:?}",
        run.calls
    );
}

#[test]
fn a_push_that_fails_stops_the_run_before_anything_is_deleted() {
    let run = start_over(
        &named(&["--yes", "--tag", "v1"]),
        "",
        &[("STUB_PUSH_FAILS", "1")],
    );
    assert_eq!(run.exit_code, 1, "{}", run.stderr);
    assert!(
        run.stderr.contains("denied: no access to the registry\n"),
        "{}",
        run.stderr
    );
    assert!(
        run.stderr
            .ends_with(&format!("FAIL  build and push {REGISTRY}/spq-devnet:v1\n")),
        "{}",
        run.stderr
    );
    assert_eq!(run.changes(), changes_of_a_whole_run("v1")[..2].to_vec());
}

#[test]
fn a_pod_that_is_not_ready_fails_the_run_with_the_pods_it_saw() {
    let run = start_over(
        &named(&["--yes"]),
        "",
        &[("STUB_NOT_READY", "tx-simulator")],
    );
    assert_eq!(run.exit_code, 1, "{}", run.stderr);
    assert!(
        run.stderr
            .contains("error: timed out waiting for the condition\n"),
        "{}",
        run.stderr
    );
    assert!(
        run.stderr
            .contains("tx-simulator-0   0/1   CrashLoopBackOff\n"),
        "{}",
        run.stderr
    );
    assert!(
        run.stderr
            .ends_with("FAIL  wait until the pods of tx-simulator are ready\n"),
        "{}",
        run.stderr
    );
    assert!(
        !run.calls
            .iter()
            .any(|call| call.contains("statefulset/api")),
        "{:?}",
        run.calls
    );
}

#[test]
fn a_chain_that_does_not_grow_fails_the_run_with_the_heights_it_saw() {
    let run = start_over(
        &named(&["--yes", "--timeout-secs", "1"]),
        "",
        &[("STUB_CHAIN_STUCK", "1"), ("STUB_FIRST_HEIGHT", "2")],
    );
    assert_eq!(run.exit_code, 1, "{}", run.stderr);
    assert!(
        run.stderr
            .contains("the 1 seconds allowed for the pods and the chain ran out with the chain at height 2, from \
             2; it had to grow by 3\n"),
        "{}",
        run.stderr
    );
    assert!(
        run.stderr
            .ends_with("FAIL  wait until the chain has grown by 3 blocks\n"),
        "{}",
        run.stderr
    );
}

#[test]
fn manifests_that_render_with_another_image_stop_the_run_before_the_cluster_is_read() {
    let run = start_over(
        &named(&["--yes", "--tag", "v1"]),
        "",
        &[("STUB_RENDERS_ANOTHER_IMAGE", "1")],
    );
    assert_eq!(run.exit_code, 1, "{}", run.stderr);
    assert_eq!(
        run.stderr,
        format!(
            "the manifests of deploy/k8s render with the images:\nspq-devnet:latest\nexpected:\n\
             {REGISTRY}/spq-devnet-tools:v1\n{REGISTRY}/spq-devnet:v1\n\
             FAIL  render the manifests with the new image\n"
        )
    );
    assert_eq!(run.calls.len(), 1, "{:?}", run.calls);
    assert!(
        run.calls[0].starts_with("kubectl kustomize "),
        "{:?}",
        run.calls
    );
}

#[test]
fn a_tree_with_uncommitted_changes_is_not_pushed_under_the_commit() {
    let changed = [("STUB_TREE_HAS_CHANGES", "1")];
    let run = start_over(&named(&["--yes"]), "", &changed);
    assert_eq!(run.exit_code, 2, "{}", run.stderr);
    assert!(
        run.stderr
            .starts_with("refused: the working tree has changes that are not committed"),
        "{}",
        run.stderr
    );
    assert_eq!(run.calls, Vec::<String>::new());

    // Under a tag of the operator's it is built, and the run says so.
    let run = start_over(
        &named(&["--yes", "--tag", "v1", "--blocks", "0"]),
        "",
        &changed,
    );
    assert_eq!(run.exit_code, 0, "{}", run.stderr);
    assert!(
        run.stdout
            .contains("note: the working tree has changes that are not committed"),
        "{}",
        run.stdout
    );
    assert_eq!(run.changes(), changes_of_a_whole_run("v1"));
}

#[test]
fn without_a_tag_the_image_is_named_after_the_commit() {
    let run = start_over(&named(&["--yes", "--blocks", "0"]), "", &[]);
    assert_eq!(run.exit_code, 0, "{}", run.stderr);
    assert_eq!(run.changes(), changes_of_a_whole_run(COMMIT));
}

#[test]
fn the_transaction_simulator_from_before_its_rename_is_shown_and_deleted() {
    let run = start_over(
        &named(&["--yes", "--tag", "v1", "--blocks", "0"]),
        "",
        &[("STUB_RENAMED_LEFT", "1")],
    );
    assert_eq!(run.exit_code, 0, "{}", run.stderr);
    for line in ["    service/wallet", "    statefulset.apps/wallet"] {
        assert!(
            run.stdout.lines().any(|shown| shown == line),
            "no line '{line}' in:\n{}",
            run.stdout
        );
    }
    // After the devnet's workloads and before its volumes, which include the old one's.
    let mut expected = changes_of_a_whole_run("v1");
    expected.insert(
        NUM_BUILD_CHANGES + 2,
        format!(
            "{HERE} delete service/wallet statefulset.apps/wallet --ignore-not-found --timeout=<left>"
        ),
    );
    assert_eq!(run.changes(), expected);
}

#[test]
fn a_volume_that_appears_after_the_confirmation_stops_the_run_before_any_deletion() {
    let run = start_over(
        &named(&["--tag", "v1"]),
        "test-namespace\n",
        &[("STUB_A_VOLUME_APPEARS", "1"), ("STUB_SECRET_EXISTS", "1")],
    );
    assert_eq!(run.exit_code, 1, "{}", run.stderr);
    // The confirmed list had two claims, and the third is named when the run stops.
    assert!(!run.stdout.contains("data-producer-3"), "{}", run.stdout);
    assert_eq!(
        run.stderr,
        "the volume claims with 'app in (spq-producer,spq-tx-simulator,spq-wallet,spq-api)' changed since they \
         were shown; nothing was deleted. Now:\n    persistentvolumeclaim/data-producer-0\n    \
         persistentvolumeclaim/data-tx-simulator-0\n    persistentvolumeclaim/data-producer-3\n\
         run again to see and confirm them\n\
         FAIL  check that the volumes are the ones that were shown\n"
    );
    // Only the two images were built and pushed.
    assert_eq!(
        run.changes(),
        changes_of_a_whole_run("v1")[..NUM_BUILD_CHANGES].to_vec()
    );
}

#[test]
fn an_old_simulator_object_that_appears_after_the_confirmation_stops_the_run_before_any_deletion() {
    let run = start_over(
        &named(&["--tag", "v1"]),
        "test-namespace\n",
        &[
            ("STUB_A_RENAMED_OBJECT_APPEARS", "1"),
            ("STUB_SECRET_EXISTS", "1"),
        ],
    );
    assert_eq!(run.exit_code, 1, "{}", run.stderr);
    assert!(
        !run.stdout.contains("statefulset.apps/wallet"),
        "{}",
        run.stdout
    );
    assert_eq!(
        run.stderr,
        "the objects of the transaction simulator from before its rename changed since they were \
         shown; nothing was deleted. Now:\n    statefulset.apps/wallet\n\
         run again to see and confirm them\n\
         FAIL  check that the transaction simulator's objects from before its rename are the \
         ones shown\n"
    );
    assert_eq!(
        run.changes(),
        changes_of_a_whole_run("v1")[..NUM_BUILD_CHANGES].to_vec()
    );
}

#[test]
fn a_cdpath_that_holds_the_repository_does_not_move_the_run() {
    let root = repository_root();
    let run = start_over(
        &named(&["--yes", "--tag", "v1", "--blocks", "0"]),
        "",
        &[("CDPATH", root.to_str().unwrap())],
    );
    assert_eq!(run.exit_code, 0, "{}", run.stderr);
    assert_eq!(run.changes(), changes_of_a_whole_run("v1"));
}

#[test]
fn the_largest_number_of_blocks_and_of_seconds_are_accepted() {
    let run = start_over(
        &named(&[
            "--dry-run",
            "--tag",
            "v1",
            "--blocks",
            "999999",
            "--timeout-secs",
            "999999",
        ]),
        "",
        &[],
    );
    assert_eq!(run.exit_code, 0, "{}", run.stderr);
    assert!(
        run.stdout
            .contains("until spq_chain_height has grown by 999999"),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("--timeout=999999s"), "{}", run.stdout);
}
