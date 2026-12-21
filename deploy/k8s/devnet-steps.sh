# shellcheck shell=bash
# The steps the scripts of this directory share: building and pushing the images, naming them in
# a copy of this directory, making the mining Secret, applying, and waiting for the pods and the
# chain. Sourced, not run.
#
# The script that sources it parses its own command line into the variables below, sets
# `usage_line`, and calls `check_shared_options`, `start_steps` and, to build, `name_the_images`:
#
#   context       the kubectl context every call on the cluster names
#   registry      where the images are pushed
#   tag           the images' tag; empty for the commit's short hash
#   platform      passed to `docker build`; empty for the machine's own
#   with_prover   true to build, apply and wait for the prover as well
#   num_blocks    the blocks a chain must grow by; 0 does not look at the chain
#   timeout_secs  how long each wait may take
#   dry_run       true to print what would change and change nothing
#
# A namespace is an argument of every step that acts on one, so a script that works on two
# names each where it means it.
#
# What the sourcing script calls, in this order, and what each leaves:
#
#   check_namespace_name   on every namespace it was given, before anything else uses one
#   check_shared_options   refuses a missing or malformed context, number or platform
#   check_build_options    where it builds: refuses a missing or malformed registry
#   start_steps            the EXIT trap, which removes `work_dir` and names the step that
#                          failed with `advice_on_failure`, a line the script sets as it goes
#   name_the_images        sets `commit`, `devnet_image` and `tools_image` (and the prover's);
#                          refuses a tree
#                          with changes unless a tag was given
#   render_manifests       after name_the_images: makes `work_dir` with the copy of this
#                          directory (`devnet_dir`, `prover_dir`) that names the images, and
#                          sets `metrics_port`
#   check_openssl          before build_and_push, where make_mining_secret will be called
#   build_and_push, make_mining_secret, apply_manifests, wait_for_devnet
#
# make_mining_secret creates the Secret `mining_secret` and fails where the namespace has one:
# the script looks first and calls it only where there is none.

# The variables above are the sourcing script's.
# shellcheck disable=SC2154

mining_secret=spq-mining
# The devnet's StatefulSets, in the order their pods are waited for.
devnet_workloads=(producer miner tx-simulator api)
# The pod whose metrics say how high the chain is. It is ready only once it has synced.
height_pod=api-0
height_metric=spq_chain_height
seconds_between_height_reads=5

refuse() {
    echo "refused: $1" >&2
    echo "usage: $usage_line" >&2
    exit 2
}

# The names go into a kustomization and onto command lines, so each is held to the characters
# its kind allows.
check_namespace_name() {
    [[ "$1" =~ ^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$ ]] || refuse "'$1' is not a namespace name"
}

check_shared_options() {
    # A context that is not named is never taken from kubectl's configuration.
    [ -n "$context" ] || refuse "--context is required: this script does not act on kubectl's current context"
    [[ "$context" =~ ^[A-Za-z0-9][A-Za-z0-9_.:@/-]*$ ]] || refuse "'$context' is not a context name this script takes"
    # No leading zero: shell arithmetic would read the number as octal.
    [[ "$num_blocks" =~ ^(0|[1-9][0-9]{0,5})$ ]] || refuse "--blocks takes a whole number below 1000000, without a leading zero, got '$num_blocks'"
    [[ "$timeout_secs" =~ ^[1-9][0-9]{0,5}$ ]] || refuse "--timeout-secs takes a whole number of seconds from 1 to 999999, without a leading zero, got '$timeout_secs'"
    [[ -z "$platform" || "$platform" =~ ^[a-z0-9]+(/[a-z0-9]+){1,2}$ ]] || refuse "'$platform' is not a platform such as linux/amd64"
    command -v kubectl >/dev/null || refuse "kubectl is not installed"
}

# What a run that builds needs beside the shared options.
check_build_options() {
    [ -n "$registry" ] || refuse "--registry is required"
    [[ "$registry" =~ ^[a-z0-9][a-z0-9._:/-]*[a-z0-9]$ ]] || refuse "'$registry' is not a registry path (no scheme, no trailing slash)"
    local tool
    for tool in docker git; do
        command -v "$tool" >/dev/null || refuse "$tool is not installed"
    done
}

step=
work_dir=
# What a script adds to the report of a failed run; empty for nothing.
advice_on_failure=
finish() {
    local status=$?
    [ -z "$work_dir" ] || rm -rf "$work_dir"
    if [ "$status" -ne 0 ] && [ -n "$step" ]; then
        [ -z "$advice_on_failure" ] || echo "$advice_on_failure" >&2
        echo "FAIL  $step" >&2
    fi
    exit "$status"
}

begin() {
    step=$1
    echo "==> $step"
}

# Finds the repository, and has the temporary files removed and a failed step named however
# the script ends.
start_steps() {
    repository_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    trap finish EXIT
}

# Reads the commit and names the images after the tag, the commit's hash unless one was given.
name_the_images() {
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
    tools_image="$registry/spq-devnet-tools:$tag"
    prover_image="$registry/spq-prover:$tag"
}

# A call on the cluster: `in_namespace <namespace> <kubectl arguments>`. The context and the
# namespace are always named.
in_namespace() {
    local namespace=$1
    shift
    kubectl --context "$context" --namespace "$namespace" "$@"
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

# A change on the cluster: `change_in_namespace <namespace> <kubectl arguments>`.
change_in_namespace() {
    local namespace=$1
    shift
    change kubectl --context "$context" --namespace "$namespace" "$@"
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

# Sets `deadline` to `timeout_secs` from now.
start_deadline() {
    deadline=$(($(date +%s) + timeout_secs))
}

# Prints the lines of its argument indented, or that there are none.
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

# Asks for `expected` to be typed, and stops the run with `stopped` unless it is.
confirm_by_typing() {
    local question=$1 expected=$2 stopped=$3 typed=
    printf '%s' "$question"
    read -r typed || true
    if [ "$typed" != "$expected" ]; then
        echo "stopped: '$typed' is not '$expected'; $stopped" >&2
        exit 1
    fi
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

# Makes `work_dir`, a temporary directory only its owner reads, which `finish` removes.
make_work_dir() {
    # Under TMPDIR on every system: without a template, BSD's mktemp does not look at it.
    local tmp_root=${TMPDIR:-/tmp}
    work_dir=$(umask 077 && mktemp -d "${tmp_root%/}/spq-devnet.XXXXXX")
}

# Copies this directory to a temporary one (`devnet_dir`, and `prover_dir` in it) and names the
# new images there, so the checkout is left as it was. Sets `metrics_port`.
render_manifests() {
    begin "render the manifests with the new image"
    if [ -n "$(git -C "$repository_root" status --porcelain)" ]; then
        echo "note: the working tree has changes that are not committed; the image is built from the tree and reports commit $commit"
    fi
    make_work_dir
    cp -R "$repository_root/deploy/k8s" "$work_dir/k8s"
    devnet_dir="$work_dir/k8s"
    prover_dir="$work_dir/k8s/prover"
    name_images "$devnet_dir/kustomization.yaml" "spq-devnet=$registry/spq-devnet" \
        "spq-devnet-tools=$registry/spq-devnet-tools"
    # Sorted as the rendered images are, whatever order that is.
    check_rendered_images "$devnet_dir" "$(printf '%s\n%s\n' "$devnet_image" "$tools_image" | sort -u)"
    if "$with_prover"; then
        name_images "$prover_dir/kustomization.yaml" \
            "spq-prover=$registry/spq-prover" "spq-devnet=$registry/spq-devnet"
        check_rendered_images "$prover_dir" "$(printf '%s\n%s' "$devnet_image" "$prover_image")"
    fi
    read_metrics_port "$devnet_dir/config.yaml"
}

# Sets `metrics_port` to the one a `config.yaml` names, and fails if the chain's height is to be
# read and there is none.
read_metrics_port() {
    metrics_port=$(sed -n 's/^ *METRICS_PORT: *"\([0-9]*\)".*/\1/p' "$1")
    if [ "$num_blocks" -gt 0 ] && { [ -z "$metrics_port" ] || [ "$metrics_port" -eq 0 ]; }; then
        echo "config.yaml sets no METRICS_PORT, which is where the chain's height is read: set one, or give --blocks 0" >&2
        exit 1
    fi
}

build_and_push() {
    local platform_args=()
    [ -z "$platform" ] || platform_args=(--platform "$platform")
    begin "build and push $devnet_image"
    change docker build ${platform_args[@]+"${platform_args[@]}"} \
        --build-arg "SPQ_NODE_COMMIT=$commit" --target node -t "$devnet_image" "$repository_root"
    change docker push "$devnet_image"
    # The same build stage as the node's, so the same build argument: it is built once.
    begin "build and push $tools_image"
    change docker build ${platform_args[@]+"${platform_args[@]}"} \
        --build-arg "SPQ_NODE_COMMIT=$commit" --target devnet-tools -t "$tools_image" \
        "$repository_root"
    change docker push "$tools_image"
    if "$with_prover"; then
        begin "build and push $prover_image"
        change docker build ${platform_args[@]+"${platform_args[@]}"} \
            -f "$repository_root/prover/Dockerfile" -t "$prover_image" "$repository_root"
        change docker push "$prover_image"
    fi
}

# Fails unless openssl, which makes the mining Secret's password, is installed. A script calls
# it once it knows a Secret is to be made, before it builds anything.
check_openssl() {
    command -v openssl >/dev/null || {
        echo "openssl is not installed, and the Secret's password is made with it" >&2
        exit 1
    }
}

# Makes the Secret of the mining calls in a namespace, with a password made here.
make_mining_secret() {
    local namespace=$1 password salt password_hash secret_dir
    begin "make the Secret $mining_secret"
    if "$dry_run"; then
        echo "would run: kubectl --context $context --namespace $namespace create secret generic $mining_secret --from-file=<private directory>/cookie --from-file=<private directory>/auth"
        return
    fi
    check_openssl
    # The password is in shell variables and in files only their owner reads. It is on no
    # command line, which other users of the machine see, and it is never printed.
    password=$(openssl rand -hex 32)
    salt=$(openssl rand -hex 16)
    password_hash=$(printf '%s' "$password" | openssl dgst -sha256 -hmac "$salt" -r | cut -d' ' -f1)
    [[ "$password" =~ ^[0-9a-f]{64}$ && "$salt" =~ ^[0-9a-f]{32}$ && "$password_hash" =~ ^[0-9a-f]{64}$ ]] || {
        echo "openssl did not give a password, a salt and a hash of the expected lengths" >&2
        exit 1
    }
    secret_dir="$work_dir/private"
    (umask 077 && mkdir -p "$secret_dir")
    (umask 077 && printf 'miner:%s' "$password" >"$secret_dir/cookie")
    (umask 077 && printf 'miner:%s$%s' "$salt" "$password_hash" >"$secret_dir/auth")
    unset password
    in_namespace "$namespace" create secret generic "$mining_secret" \
        --from-file="$secret_dir/cookie" --from-file="$secret_dir/auth"
    rm "$secret_dir/cookie" "$secret_dir/auth"
}

apply_manifests() {
    local namespace=$1
    begin "apply the devnet"
    change_in_namespace "$namespace" apply -k "$devnet_dir"
    if "$with_prover"; then
        begin "apply the prover"
        change_in_namespace "$namespace" apply -k "$prover_dir"
    fi
}

# Waits until every pod of a StatefulSet is ready, and shows the namespace's pods if not.
wait_until_ready() {
    local namespace=$1 workload=$2
    if ! change_in_namespace "$namespace" rollout status "statefulset/$workload" --timeout="$(seconds_left "$deadline")s"; then
        echo "the pods of $workload are not all ready; the pods of $namespace:" >&2
        in_namespace "$namespace" get pods -o wide >&2 || true
        return 1
    fi
}

# The chain's height as the height pod's metrics give it, or nothing and a failure, with the
# reason on stderr.
chain_height() {
    local namespace=$1 exposition
    # The read has the time that is left and no more: kubectl has no request timeout of its own.
    exposition=$(in_namespace "$namespace" get --request-timeout="$(seconds_left "$deadline")s" --raw \
        "/api/v1/namespaces/$namespace/pods/$height_pod:$metrics_port/proxy/metrics") || return 1
    echo "$exposition" | sed -n "s/^$height_metric \([0-9][0-9]*\)$/\1/p" | grep . || {
        echo "the metrics of $height_pod have no $height_metric" >&2
        return 1
    }
}

# Waits, with one deadline for all of it, until every pod of a namespace's devnet is ready and
# its chain has grown by `num_blocks`. Sets `height` to the last height read.
wait_for_devnet() {
    local namespace=$1 workload first_height='' height_read
    height=
    start_deadline
    for workload in "${devnet_workloads[@]}"; do
        begin "wait until the pods of $workload are ready"
        wait_until_ready "$namespace" "$workload"
    done
    if "$with_prover"; then
        # The proving workers are not waited for: they need large machines a cluster may add late.
        begin "wait until the prover is ready"
        wait_until_ready "$namespace" prover
    fi
    [ "$num_blocks" -gt 0 ] || return 0

    begin "wait until the chain has grown by $num_blocks blocks"
    if "$dry_run"; then
        echo "would read: kubectl --context $context --namespace $namespace get --raw /api/v1/namespaces/$namespace/pods/$height_pod:$metrics_port/proxy/metrics, every $seconds_between_height_reads seconds, until $height_metric has grown by $num_blocks"
        return
    fi
    while :; do
        if height_read=$(chain_height "$namespace"); then
            height=$height_read
            [ -n "$first_height" ] || first_height=$height
            if [ "$height" -ge $((first_height + num_blocks)) ]; then
                echo "the chain is at height $height, from $first_height"
                return
            fi
        fi
        if [ "$(date +%s)" -ge "$deadline" ]; then
            echo "the $timeout_secs seconds allowed for the pods and the chain ran out with the chain at height ${height:-unknown}, from ${first_height:-unknown}; it had to grow by $num_blocks" >&2
            in_namespace "$namespace" get pods -o wide >&2 || true
            exit 1
        fi
        sleep "$seconds_between_height_reads"
    done
}
