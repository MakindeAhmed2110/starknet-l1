# A Helm chart for one cluster of a devnet

A devnet spread over several Kubernetes clusters, one producer per cluster, is this chart
installed once in each, with a values file per cluster. In one cluster it deploys:

| What | How |
|---|---|
| The block producer `producer.number` | A StatefulSet of one pod with its volume. Its P2P port is exposed to the other clusters by a Service of type LoadBalancer on `producer.p2pIP`, a reserved regional address. Its mining port is open only inside the cluster. |
| A miner on that producer | A Deployment (`spq-miner`, no node), calling the producer's mining port in the cluster with the `cookie` key of the mining Secret. Its blocks pay the producer's reward address unless `miner.rewardAddress` is set. |
| The API node | A StatefulSet serving the JSON-RPC API, behind a GKE Ingress on the reserved global address `api.globalStaticIPName`, over plain HTTP unless `api.tls` is on. Its BackendConfig checks `GET /health` and attaches the Cloud Armor policy `api.cloudArmorPolicy` when set. |
| The transaction simulator (`simulator.enabled`) | A StatefulSet that funds and signs payments between its own workers. |
| The prover, its workers and a syncer (`prover.enabled`, off by default) | As `deploy/k8s/prover`; `prover.workers.spot` puts the workers on spot machines. |
| A PodMonitoring (`metrics.podMonitoring`) | Google Managed Prometheus scrapes every pod that serves metrics. |
| The network's ConfigMap | From `network` and `ports`. |

The pods start from the same entrypoint as `deploy/k8s` (`deploy/k8s/entrypoint.sh`). The chart
gives the producer its number in `PRODUCER_NUMBER` and its peers in `PEERS`: the producers of
the other clusters, `peers`. The other nodes get this cluster's producer and those same
`peers`. The miner gets its producer in `MINING_RPC_URL`.

## Values

Required, with no default. The render fails without them:

- `images.<role>.repository` and `images.<role>.tag` for `producer`, and for `miner`,
  `simulator`, `api` and `prover` when each is enabled. The syncer runs the `api` image, so
  `prover.enabled` needs the `api` image too.
- `producer.number`: 1 to `network.producers`, a different one in every cluster.
- `producer.p2pIP`: the reserved regional address of this cluster's producer.
- `mining.existingSecret`: a Secret the operator creates beforehand, with the keys `auth`
  (`user:salt$hash`) and `cookie` (`user:password`), as in `deploy/k8s/README.md`, "The mining
  credential". Credentials never go in values.
- `api.globalStaticIPName`, while `api.ingress.enabled` is on, and `api.tls.secretName` with
  `api.tls.enabled`.

Usually set: `peers`, the `IPv4:port` P2P addresses of the other clusters' producers.

The images must have this chart's entrypoint, which reads `PRODUCER_NUMBER` and `PEERS`: an
image built before it dials names this chart does not make.

**`network` and `ports` must be identical in the values of every cluster.** A node with
a different network ID, scheme, block interval, difficulty, price bounds or genesis
allocation starts another chain and needs fresh volumes. Keep the proof format consistent.
`network.minPrice` and `network.maxPrice` set the bid bounds in base units per gas.
They default to `"10000000000"` and `"200000000000000"`. The maximum excludes alerts.

**Simulators.** Give every cluster a distinct, stable `producer.number`. The
simulator combines it with its StatefulSet ordinal to derive its own accounts.
Genesis funds only the shared simulator source and the demo faucet. Start with
fresh data when switching to this genesis.

Change `simulator.accounts`, `simulator.targetTps` or `simulator.signingWorkers`
to adjust a running simulator. Set `simulator.targetTps` to an integer from 0 to 100.
Replace fractional overrides before upgrading. Budget one CPU per busy signer in
`simulator.resources.requests.cpu` when sizing the pod.
These values update a dedicated ConfigMap. Once Kubernetes projects the file,
the simulator picks up the settings without a restart. Set accounts or targetTps to zero
to pause. See [simulator settings](../../../docs/DEVNET.md#configure-a-simulator).

Leave `prover.enabled: false` in all clusters but one so only one prover handles
each range.

The values files, with their addresses and names of cloud resources, belong in a private
repository, not this one. `values.example.yaml` shows one with placeholders.

## Install

A version tag of this repository on a commit that has the chart's publishing job, such as a
future `v0.1.0-rc.3`, publishes the chart as version `0.1.0-rc.3` to the OCI repository the
repository variable `HELM_REPOSITORY` names (`.github/workflows/publish-images.yml`), beside the
images of the same tag. The tag must be `v<major>.<minor>.<patch>[-<pre-release>]` and make a
valid `helm.sh/chart` label (at most 63 characters, ending alphanumeric); for a tag the images'
check accepts but this one does not, the images are published and the chart job fails. A tag
on an older commit, as `v0.1.0-rc.1` and `v0.1.0-rc.2` are, has no chart. Install a published
chart (`oci://<HELM_REPOSITORY>/starknet-l1 --version <version>`) or, as below, this directory.

Once per cluster, with that cluster's values file:

```
kubectl create namespace <namespace>
kubectl create secret generic spq-mining -n <namespace> \
    --from-file=auth=<auth file> --from-file=cookie=<cookie file>
helm install <release> deploy/helm/starknet-l1 -n <namespace> -f <cluster values file>
```

`helm upgrade` with the same arguments applies a change, but not one to a `storage` value:
Kubernetes does not change a StatefulSet's volume claims, so that takes a new release, or the
StatefulSet deleted with `--cascade=orphan` and the claims resized by hand. A change to the network ConfigMap
restarts every pod. The resources are named after the release, so install one release per
namespace.
