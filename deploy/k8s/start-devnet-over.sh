#!/usr/bin/env bash
# Starts a Kubernetes devnet over on the current commit: a new image, a new chain. It does the
# hand steps of README.md ("Deploy", "The mining credential", "Start over") in one run:
#
#   1. builds the devnet's two images from the working tree, with the commit as SPQ_NODE_COMMIT,
#      and pushes them to <registry>/spq-devnet:<tag> (the node) and
#      <registry>/spq-devnet-tools:<tag> (the miner and the transaction simulator);
#   2. makes the Secret `spq-mining` if the namespace has none (an existing one is kept);
#   3. deletes the devnet's workloads and the volumes of the producers, the transaction
#      simulator and the API node, so the chain and every account's history are gone, and the
#      transaction simulator of a devnet applied before it was renamed from `wallet`;
#   4. applies the manifests with the new images;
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

# shellcheck source-path=SCRIPTDIR source=devnet-steps.sh
. "$(dirname "$0")/devnet-steps.sh"

# The volumes that hold a chain: the labels of the pods whose claims are deleted. `spq-wallet`
# is the transaction simulator's label from before it was renamed.
devnet_volume_selector='app in (spq-producer,spq-tx-simulator,spq-wallet,spq-api)'
# The transaction simulator of a devnet applied before it was renamed from `wallet`. This
# directory no longer holds it, so `delete -k` leaves it, and it would go on signing for the
# funded accounts beside the new one.
renamed_objects=(statefulset/wallet service/wallet)
prover_volume_selector='app=spq-prover'

usage() {
    sed -n '2,/^set -euo/p' "$0" | sed -e '$d' -e 's/^# \{0,1\}//'
}

usage_line="$0 --context <context> --namespace <namespace> --registry <registry> [--tag <tag>] [--platform <platform>] [--with-prover] [--blocks <n>] [--timeout-secs <n>] [--yes] [--dry-run]"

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
check_namespace_name "$namespace"
check_shared_options
check_build_options
start_steps
name_the_images

render_manifests

begin "read the cluster"
kubectl config get-contexts "$context" -o name >/dev/null
in_namespace "$namespace" get namespace "$namespace" -o name >/dev/null
image_now=$(in_namespace "$namespace" get statefulset producer --ignore-not-found \
    -o jsonpath='{.spec.template.spec.containers[0].image}')
secret_now=$(in_namespace "$namespace" get secret "$mining_secret" --ignore-not-found -o name)
objects_to_delete=$(in_namespace "$namespace" get -k "$devnet_dir" --ignore-not-found -o name)
renamed_objects_to_delete=$(in_namespace "$namespace" get "${renamed_objects[@]}" --ignore-not-found -o name)
volumes_to_delete=$(in_namespace "$namespace" get persistentvolumeclaim -l "$devnet_volume_selector" -o name)
if "$with_prover"; then
    prover_objects_to_delete=$(in_namespace "$namespace" get -k "$prover_dir" --ignore-not-found -o name)
    prover_volumes_to_delete=$(in_namespace "$namespace" get persistentvolumeclaim -l "$prover_volume_selector" -o name)
fi

echo
echo "context:    $context"
echo "namespace:  $namespace"
echo "image now:  ${image_now:-none (no producer StatefulSet)}"
echo "image new:  $devnet_image (commit $commit)"
echo "tools:      $tools_image"
if [ -n "$secret_now" ]; then
    echo "Secret:     $mining_secret exists and is kept"
else
    echo "Secret:     $mining_secret is missing and will be made"
    # Found now, before anything is built or pushed. A dry run makes no Secret and goes on to
    # print the whole plan.
    "$dry_run" || check_openssl
fi
echo "Deleted, with the chain and every account's history on it:"
list "$objects_to_delete"
[ -z "$renamed_objects_to_delete" ] || list "$renamed_objects_to_delete"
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
    confirm_by_typing "Type the namespace's name to delete the above and start over: " \
        "$namespace" "nothing was changed"
fi

build_and_push

[ -n "$secret_now" ] || make_mining_secret "$namespace"

# Deletes the objects named, one per line: the ones that were shown and confirmed. A claim
# made after the check below is not deleted; a pod that starts on one refuses the new chain,
# and the wait for the pods fails on it.
delete_named() {
    local name names=()
    [ -n "$1" ] || return 0
    while IFS= read -r name; do
        names+=("$name")
    done <<<"$1"
    # An object that went away since it was listed is what this step wants: not a failure,
    # which would stop the run between the deletion and the apply.
    change_in_namespace "$namespace" delete "${names[@]}" --ignore-not-found \
        --timeout="$(seconds_left "$deadline")s"
}

# Fails unless the volume claims of a selector are still the ones that were shown: the build
# and the push took time, and what is deleted is what was confirmed, no more and no less.
check_volumes_unchanged() {
    local selector=$1 shown=$2 now
    now=$(in_namespace "$namespace" get persistentvolumeclaim -l "$selector" -o name)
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
begin "check that the transaction simulator's objects from before its rename are the ones shown"
renamed_objects_now=$(in_namespace "$namespace" get "${renamed_objects[@]}" --ignore-not-found -o name)
if [ "$renamed_objects_now" != "$renamed_objects_to_delete" ]; then
    echo "the objects of the transaction simulator from before its rename changed since they were shown; nothing was deleted. Now:" >&2
    list "$renamed_objects_now" >&2
    echo "run again to see and confirm them" >&2
    exit 1
fi

start_deadline
if "$with_prover"; then
    begin "delete the prover, its workers, the syncer and the prover's volume"
    change_in_namespace "$namespace" delete -k "$prover_dir" --ignore-not-found --timeout="$(seconds_left "$deadline")s"
    delete_named "$prover_volumes_to_delete"
fi
begin "delete the devnet's workloads and volumes"
change_in_namespace "$namespace" delete -k "$devnet_dir" --ignore-not-found --timeout="$(seconds_left "$deadline")s"
delete_named "$renamed_objects_to_delete"
delete_named "$volumes_to_delete"

apply_manifests "$namespace"
wait_for_devnet "$namespace"

step=
if "$dry_run"; then
    echo "--dry-run: nothing was changed."
else
    echo "done: $namespace runs $devnet_image and $tools_image on a new chain."
fi
