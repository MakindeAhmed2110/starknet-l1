#!/usr/bin/env bash
# Starts a Kubernetes devnet over on the current commit: a new image, a new chain. It does the
# hand steps of README.md ("Deploy", "The mining credential", "Start over") in one run:
#
#   1. builds the devnet image from the working tree, with the commit as SPQ_NODE_COMMIT, and
#      pushes it to <registry>/spq-devnet:<tag>;
#   2. makes the Secret `spq-mining` if the namespace has none (an existing one is kept);
#   3. deletes the devnet's workloads and the volumes of the producers, the wallet and the API
#      node, so the chain and every account's history are gone;
#   4. applies the manifests with the new image;
#   5. waits until every pod is ready and the chain has grown by a few blocks.
#
# It acts only on the context and the namespace named on its command line, never on what
# kubectl points at. Before it changes anything it prints the context, the namespace, the image
# that runs now and every object it will delete, and stops unless the operator types the
# namespace's name (or --yes was given). The image is named in a copy of this directory, so
# the checkout is left as it was.
#
#   deploy/k8s/start-devnet-over.sh --context <context> --namespace <namespace> \
#       --registry <registry> [options]
#
#   --tag <tag>           The images' tag. Default: the commit's short hash, which is refused
#                         when the working tree has changes that are not committed. Give a
#                         tag no image was pushed under: a node that has pulled a tag does
#                         not pull it again.
#   --platform <platform> Passed to `docker build`, for a cluster whose machines differ from
#                         the one that builds (linux/amd64 from an Apple silicon laptop).
#   --with-prover         Start the prover over too ("Operate the prover"): build and push
#                         <registry>/spq-prover:<tag>, delete the prover, its workers, the
#                         syncer and the prover's volume, and apply them again.
#   --blocks <n>          The blocks the chain must grow by before the run counts as done.
#                         Default 3; 0 does not look at the chain; below 1000000.
#   --timeout-secs <n>    How long the deletion may take, and again how long the pods and the
#                         chain may take. Default 1200; from 1 to 999999.
#   --yes                 Do not ask for the namespace's name.
#   --dry-run             Read the cluster, print what would be deleted and every command that
#                         would change something, and change nothing: no build, no push, no
#                         Secret, no deletion, no apply.
#
# Needs docker, kubectl and git, and openssl where the Secret is to be made. Prints one line
# per step; a failure names the step that failed and shows what the failing command printed.
set -euo pipefail
# With CDPATH set, `cd` to a relative path may go elsewhere and prints where it went.
unset CDPATH

mining_secret=spq-mining
# The devnet's StatefulSets, in the order their pods are waited for.
devnet_workloads=(producer miner wallet api)
# The volumes that hold a chain: the labels of the pods whose claims are deleted.
devnet_volume_selector='app in (spq-producer,spq-wallet,spq-api)'
prover_volume_selector='app=spq-prover'
# The pod whose metrics say how high the chain is. It is ready only once it has synced.
height_pod=api-0
height_metric=spq_chain_height
seconds_between_height_reads=5

usage() {
    sed -n '2,/^set -euo/p' "$0" | sed -e '$d' -e 's/^# \{0,1\}//'
}

refuse() {
    echo "refused: $1" >&2
    echo "usage: $0 --context <context> --namespace <namespace> --registry <registry> [--tag <tag>] [--platform <platform>] [--with-prover] [--blocks <n>] [--timeout-secs <n>] [--yes] [--dry-run]" >&2
    exit 2
}

context=
namespace=
registry=
tag=
platform=
with_prover=false
num_blocks=3
timeout_secs=1200
confirmed=false
dry_run=false

while [ $# -gt 0 ]; do
    case "$1" in
        --context | --namespace | --registry | --tag | --platform | --blocks | --timeout-secs)
            [ $# -ge 2 ] || refuse "$1 needs a value"
            case "$1" in
                --context) context=$2 ;;
                --namespace) namespace=$2 ;;
                --registry) registry=$2 ;;
                --tag) tag=$2 ;;
                --platform) platform=$2 ;;
                --blocks) num_blocks=$2 ;;
                --timeout-secs) timeout_secs=$2 ;;
            esac
            shift 2
            ;;
        --with-prover)
            with_prover=true
            shift
            ;;
        --yes)
            confirmed=true
            shift
            ;;
        --dry-run)
            dry_run=true
            shift
            ;;
        -h | --help)
            usage
            exit 0
            ;;
        *) refuse "unknown argument '$1'" ;;
    esac
done

# A context or a namespace that is not named is never taken from kubectl's configuration.
[ -n "$context" ] || refuse "--context is required: this script does not act on kubectl's current context"
[ -n "$namespace" ] || refuse "--namespace is required: this script does not act on kubectl's current namespace"
[ -n "$registry" ] || refuse "--registry is required"
# The names go into a kustomization and onto command lines, so each is held to the characters
# its kind allows.
[[ "$context" =~ ^[A-Za-z0-9][A-Za-z0-9_.:@/-]*$ ]] || refuse "'$context' is not a context name this script takes"
[[ "$namespace" =~ ^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$ ]] || refuse "'$namespace' is not a namespace name"
[[ "$registry" =~ ^[a-z0-9][a-z0-9._:/-]*[a-z0-9]$ ]] || refuse "'$registry' is not a registry path (no scheme, no trailing slash)"
# No leading zero: shell arithmetic would read the number as octal.
[[ "$num_blocks" =~ ^(0|[1-9][0-9]{0,5})$ ]] || refuse "--blocks takes a whole number below 1000000, without a leading zero, got '$num_blocks'"
[[ "$timeout_secs" =~ ^[1-9][0-9]{0,5}$ ]] || refuse "--timeout-secs takes a whole number of seconds from 1 to 999999, without a leading zero, got '$timeout_secs'"
[[ -z "$platform" || "$platform" =~ ^[a-z0-9]+(/[a-z0-9]+){1,2}$ ]] || refuse "'$platform' is not a platform such as linux/amd64"

for tool in docker kubectl git; do
    command -v "$tool" >/dev/null || refuse "$tool is not installed"
done

repository_root=$(cd "$(dirname "$0")/../.." && pwd)
commit=$(git -C "$repository_root" rev-parse --short HEAD)
if [ -z "$tag" ]; then
    # A tag names one image: nodes keep the image they pulled under a tag, so a tree that is
    # not the commit must not be pushed under the commit's name.
    [ -z "$(git -C "$repository_root" status --porcelain)" ] ||
        refuse "the working tree has changes that are not committed, so the image is not the commit's: commit them, or name the image with --tag (one no image was pushed under)"
    tag=$commit
fi
[[ "$tag" =~ ^[A-Za-z0-9_][A-Za-z0-9_.-]{0,127}$ ]] || refuse "'$tag' is not an image tag"
devnet_image="$registry/spq-devnet:$tag"
prover_image="$registry/spq-prover:$tag"

step=
work_dir=
finish() {
    local status=$?
    [ -z "$work_dir" ] || rm -rf "$work_dir"
    if [ "$status" -ne 0 ] && [ -n "$step" ]; then
        echo "FAIL  $step" >&2
    fi
    exit "$status"
}
trap finish EXIT

begin() {
    step=$1
    echo "==> $step"
}

# The cluster is always named: every kubectl call on it starts with these words.
kubectl_here=(kubectl --context "$context" --namespace "$namespace")
cluster() {
    "${kubectl_here[@]}" "$@"
}

# Runs a command that changes something, or with --dry-run prints it. The copy of this
# directory is printed by what it is, not by its temporary path.
change() {
    if "$dry_run"; then
        local word line=
        for word in "$@"; do
            word=${word//$work_dir\/k8s/<copy of deploy/k8s>}
            # A word with a space in it is one argument: quoted, as a shell would need it.
            [[ "$word" != *" "* || "$word" == "<copy of deploy/k8s>"* ]] || word="'$word'"
            line+=" $word"
        done
        echo "would run:$line"
    else
        "$@"
    fi
}

# Seconds left until `deadline` (seconds since the epoch), and 1 once it has passed, so a
# kubectl call that is given them fails on its own timeout and says what it was waiting for.
# With --dry-run, the whole time allowed, so what is printed does not depend on the clock.
seconds_left() {
    if "$dry_run"; then
        echo "$timeout_secs"
        return
    fi
    local left=$(($1 - $(date +%s)))
    [ "$left" -ge 1 ] || left=1
    echo "$left"
}

# Replaces the images a kustomization names by `name=image` pairs. The `images:` block must be
# the last one of the file, since everything from it on is written again.
name_images() {
    local kustomization=$1 pair
    shift
    if awk '/^images:/ { seen = 1; next } seen && /^[^ #]/ { found = 1 } END { exit !found }' "$kustomization"; then
        echo "${kustomization//$work_dir\/k8s/deploy/k8s} has a block after 'images:', which this script would drop: move 'images:' to the end" >&2
        return 1
    fi
    sed '/^images:/,$d' "$kustomization" >"$kustomization.head"
    {
        cat "$kustomization.head"
        echo "images:"
        for pair in "$@"; do
            printf '  - name: "%s"\n    newName: "%s"\n    newTag: "%s"\n' \
                "${pair%%=*}" "${pair#*=}" "$tag"
        done
    } >"$kustomization"
    rm "$kustomization.head"
}

# Fails unless the manifests of `directory` render with exactly the images given, one per line
# and sorted.
check_rendered_images() {
    local directory=$1 expected=$2 rendered
    rendered=$(kubectl kustomize "$directory" | sed -n 's/^ *\(- \)\{0,1\}image: *//p' | sort -u)
    if [ "$rendered" != "$expected" ]; then
        echo "the manifests of ${directory//$work_dir\/k8s/deploy/k8s} render with the images:" >&2
        echo "$rendered" >&2
        echo "expected:" >&2
        echo "$expected" >&2
        return 1
    fi
}

begin "render the manifests with the new image"
if [ -n "$(git -C "$repository_root" status --porcelain)" ]; then
    echo "note: the working tree has changes that are not committed; the image is built from the tree and reports commit $commit"
fi
# Under TMPDIR on every system: without a template, BSD's mktemp does not look at it.
tmp_root=${TMPDIR:-/tmp}
work_dir=$(umask 077 && mktemp -d "${tmp_root%/}/start-devnet-over.XXXXXX")
cp -R "$repository_root/deploy/k8s" "$work_dir/k8s"
devnet_dir="$work_dir/k8s"
prover_dir="$work_dir/k8s/prover"
name_images "$devnet_dir/kustomization.yaml" "spq-devnet=$registry/spq-devnet"
check_rendered_images "$devnet_dir" "$devnet_image"
if "$with_prover"; then
    name_images "$prover_dir/kustomization.yaml" \
        "spq-prover=$registry/spq-prover" "spq-devnet=$registry/spq-devnet"
    check_rendered_images "$prover_dir" "$(printf '%s\n%s' "$devnet_image" "$prover_image")"
fi
metrics_port=$(sed -n 's/^ *METRICS_PORT: *"\([0-9]*\)".*/\1/p' "$devnet_dir/config.yaml")
if [ "$num_blocks" -gt 0 ] && { [ -z "$metrics_port" ] || [ "$metrics_port" -eq 0 ]; }; then
    echo "config.yaml sets no METRICS_PORT, which is where the chain's height is read: set one, or give --blocks 0" >&2
    exit 1
fi

begin "read the cluster"
kubectl config get-contexts "$context" -o name >/dev/null
cluster get namespace "$namespace" -o name >/dev/null
image_now=$(cluster get statefulset producer --ignore-not-found \
    -o jsonpath='{.spec.template.spec.containers[0].image}')
secret_now=$(cluster get secret "$mining_secret" --ignore-not-found -o name)
objects_to_delete=$(cluster get -k "$devnet_dir" --ignore-not-found -o name)
volumes_to_delete=$(cluster get persistentvolumeclaim -l "$devnet_volume_selector" -o name)
if "$with_prover"; then
    prover_objects_to_delete=$(cluster get -k "$prover_dir" --ignore-not-found -o name)
    prover_volumes_to_delete=$(cluster get persistentvolumeclaim -l "$prover_volume_selector" -o name)
fi

list() {
    if [ -n "$1" ]; then
        local name
        while IFS= read -r name; do
            echo "    $name"
        done <<<"$1"
    else
        echo "    (nothing)"
    fi
}
echo
echo "context:    $context"
echo "namespace:  $namespace"
echo "image now:  ${image_now:-none (no producer StatefulSet)}"
echo "image new:  $devnet_image (commit $commit)"
if [ -n "$secret_now" ]; then
    echo "Secret:     $mining_secret exists and is kept"
else
    echo "Secret:     $mining_secret is missing and will be made"
    # Found now, before anything is built or pushed.
    command -v openssl >/dev/null || {
        echo "openssl is not installed, and the Secret's password is made with it" >&2
        exit 1
    }
fi
echo "Deleted, with the chain and every account's history on it:"
list "$objects_to_delete"
list "$volumes_to_delete"
if "$with_prover"; then
    echo "prover:     $prover_image"
    echo "Deleted, with the proofs made so far:"
    list "$prover_objects_to_delete"
    list "$prover_volumes_to_delete"
fi
echo

if "$dry_run"; then
    echo "--dry-run: nothing below is run."
elif ! "$confirmed"; then
    begin "confirm"
    printf "Type the namespace's name to delete the above and start over: "
    typed=
    read -r typed || true
    if [ "$typed" != "$namespace" ]; then
        echo "stopped: '$typed' is not '$namespace'; nothing was changed" >&2
        exit 1
    fi
fi

begin "build and push $devnet_image"
platform_args=()
[ -z "$platform" ] || platform_args=(--platform "$platform")
change docker build ${platform_args[@]+"${platform_args[@]}"} \
    --build-arg "SPQ_NODE_COMMIT=$commit" -t "$devnet_image" "$repository_root"
change docker push "$devnet_image"
if "$with_prover"; then
    begin "build and push $prover_image"
    change docker build ${platform_args[@]+"${platform_args[@]}"} \
        -f "$repository_root/prover/Dockerfile" -t "$prover_image" "$repository_root"
    change docker push "$prover_image"
fi

if [ -z "$secret_now" ]; then
    begin "make the Secret $mining_secret"
    if "$dry_run"; then
        echo "would run: kubectl --context $context --namespace $namespace create secret generic $mining_secret --from-file=<private directory>/cookie --from-file=<private directory>/auth"
    else
        # The password is in shell variables and in files only their owner reads. It is on no
        # command line, which other users of the machine see, and it is never printed.
        password=$(openssl rand -hex 32)
        salt=$(openssl rand -hex 16)
        password_hash=$(printf '%s' "$password" | openssl dgst -sha256 -hmac "$salt" -r | cut -d' ' -f1)
        [[ "$password" =~ ^[0-9a-f]{64}$ && "$salt" =~ ^[0-9a-f]{32}$ && "$password_hash" =~ ^[0-9a-f]{64}$ ]] || {
            echo "openssl did not give a password, a salt and a hash of the expected lengths" >&2
            exit 1
        }
        secret_dir="$work_dir/secret"
        (umask 077 && mkdir "$secret_dir")
        (umask 077 && printf 'miner:%s' "$password" >"$secret_dir/cookie")
        (umask 077 && printf 'miner:%s$%s' "$salt" "$password_hash" >"$secret_dir/auth")
        unset password
        cluster create secret generic "$mining_secret" \
            --from-file="$secret_dir/cookie" --from-file="$secret_dir/auth"
        rm -r "$secret_dir"
    fi
fi

# Deletes the volume claims named, one per line: the ones that were shown and confirmed. A
# claim made after the check above is not deleted; a pod that starts on one refuses the new
# chain, and the wait below fails on it.
delete_volumes() {
    local name names=()
    [ -n "$1" ] || return 0
    while IFS= read -r name; do
        names+=("$name")
    done <<<"$1"
    # A claim that went away since it was listed is what this step wants: not a failure, which
    # would stop the run between the deletion and the apply.
    change "${kubectl_here[@]}" delete "${names[@]}" --ignore-not-found \
        --timeout="$(seconds_left "$deadline")s"
}

# Fails unless the volume claims of a selector are still the ones that were shown: the build
# and the push took time, and what is deleted is what was confirmed, no more and no less.
check_volumes_unchanged() {
    local selector=$1 shown=$2 now
    now=$("${kubectl_here[@]}" get persistentvolumeclaim -l "$selector" -o name)
    if [ "$now" != "$shown" ]; then
        echo "the volume claims with '$selector' changed since they were shown; nothing was deleted. Now:" >&2
        list "$now" >&2
        echo "run again to see and confirm them" >&2
        return 1
    fi
}

begin "check that the volumes are the ones that were shown"
check_volumes_unchanged "$devnet_volume_selector" "$volumes_to_delete"
if "$with_prover"; then
    check_volumes_unchanged "$prover_volume_selector" "$prover_volumes_to_delete"
fi

deadline=$(($(date +%s) + timeout_secs))
if "$with_prover"; then
    begin "delete the prover, its workers, the syncer and the prover's volume"
    change "${kubectl_here[@]}" delete -k "$prover_dir" --ignore-not-found --timeout="$(seconds_left "$deadline")s"
    delete_volumes "$prover_volumes_to_delete"
fi
begin "delete the devnet's workloads and volumes"
change "${kubectl_here[@]}" delete -k "$devnet_dir" --ignore-not-found --timeout="$(seconds_left "$deadline")s"
delete_volumes "$volumes_to_delete"

begin "apply the devnet"
change "${kubectl_here[@]}" apply -k "$devnet_dir"
if "$with_prover"; then
    begin "apply the prover"
    change "${kubectl_here[@]}" apply -k "$prover_dir"
fi

# Waits until every pod of a StatefulSet is ready, and shows the namespace's pods if not.
wait_until_ready() {
    local workload=$1
    if ! change "${kubectl_here[@]}" rollout status "statefulset/$workload" --timeout="$(seconds_left "$deadline")s"; then
        echo "the pods of $workload are not all ready; the pods of $namespace:" >&2
        cluster get pods -o wide >&2 || true
        return 1
    fi
}

# The chain's height as the height pod's metrics give it, or nothing and a failure, with the
# reason on stderr.
chain_height() {
    local exposition
    # The read has the time that is left and no more: kubectl has no request timeout of its own.
    exposition=$(cluster get --request-timeout="$(seconds_left "$deadline")s" --raw \
        "/api/v1/namespaces/$namespace/pods/$height_pod:$metrics_port/proxy/metrics") || return 1
    echo "$exposition" | sed -n "s/^$height_metric \([0-9][0-9]*\)$/\1/p" | grep . || {
        echo "the metrics of $height_pod have no $height_metric" >&2
        return 1
    }
}

deadline=$(($(date +%s) + timeout_secs))
for workload in "${devnet_workloads[@]}"; do
    begin "wait until the pods of $workload are ready"
    wait_until_ready "$workload"
done
if "$with_prover"; then
    # The proving workers are not waited for: they need large machines a cluster may add late.
    begin "wait until the prover is ready"
    wait_until_ready prover
fi

if [ "$num_blocks" -gt 0 ]; then
    begin "wait until the chain has grown by $num_blocks blocks"
    if "$dry_run"; then
        echo "would read: kubectl --context $context --namespace $namespace get --raw /api/v1/namespaces/$namespace/pods/$height_pod:$metrics_port/proxy/metrics, every $seconds_between_height_reads seconds, until $height_metric has grown by $num_blocks"
    else
        first_height=
        height=
        while :; do
            if height_read=$(chain_height); then
                height=$height_read
                [ -n "$first_height" ] || first_height=$height
                if [ "$height" -ge $((first_height + num_blocks)) ]; then
                    echo "the chain is at height $height, from $first_height"
                    break
                fi
            fi
            if [ "$(date +%s)" -ge "$deadline" ]; then
                echo "the $timeout_secs seconds allowed for the pods and the chain ran out with the chain at height ${height:-unknown}, from ${first_height:-unknown}; it had to grow by $num_blocks" >&2
                cluster get pods -o wide >&2 || true
                exit 1
            fi
            sleep "$seconds_between_height_reads"
        done
    fi
fi

step=
if "$dry_run"; then
    echo "--dry-run: nothing was changed."
else
    echo "done: $namespace runs $devnet_image on a new chain."
fi
