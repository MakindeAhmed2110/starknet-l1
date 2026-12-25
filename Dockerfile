# The two images of a Starknet L1 devnet, each with the entrypoint that turns a pod's
# environment into its command line (deploy/k8s/entrypoint.sh):
#   node          (the default) the node, `spq-devnet`: the one an outside operator runs. It
#                 starts `spq-devnet run --data-dir /data` and adds the arguments after the
#                 image's name (docs/DEVNET.md, "A node in Docker"); pods start the entrypoint
#                 by their `command`
#   devnet-tools  the miner, `spq-miner`, and the transaction simulator, `spq-tx-simulator`,
#                 which only the team's devnets run, from the entrypoint
#
#   docker build --build-arg SPQ_NODE_COMMIT=$(git rev-parse --short HEAD) \
#       -t <registry>/spq-devnet:<tag> .
#   docker build --build-arg SPQ_NODE_COMMIT=$(git rev-parse --short HEAD) \
#       --target devnet-tools -t <registry>/spq-devnet-tools:<tag> .
#
# Both builds share the build stage, so give them the same SPQ_NODE_COMMIT.

# rustup installs the toolchain that rust-toolchain.toml pins. The base images are pinned by
# digest, after the tag the digest was taken from; to update one, take the tag's current digest
# (`docker buildx imagetools inspect <tag>`).
FROM rust:slim-bookworm@sha256:e7e97f5b70b6b2ddad4aa07a235d2cf56863618ea254483aebf9e93fbac6f3bc AS build
WORKDIR /src
COPY . .
# The commit the binary says it was built from (the API's `spq_getNetwork`); empty for none.
# Every RUN after an ARG has it in its environment, and runs again when its value changes.
ARG SPQ_NODE_COMMIT=""
RUN cargo build --release --locked -p starknet-pq-devnet -p starknet-pq-tx-simulator

FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e AS runtime
RUN useradd --uid 10001 --create-home spq && mkdir /data && chown 10001 /data
# The mode is set here, so the image does not depend on the mode of the file in the checkout.
COPY --chmod=0755 deploy/k8s/entrypoint.sh /usr/local/bin/spq-entrypoint
USER 10001
ENTRYPOINT ["/usr/local/bin/spq-entrypoint"]

FROM runtime AS devnet-tools
COPY --from=build /src/target/release/spq-miner /usr/local/bin/spq-miner
COPY --from=build /src/target/release/spq-tx-simulator /usr/local/bin/spq-tx-simulator

# Last, so that a build that names no target makes the node's image.
FROM runtime AS node
COPY --from=build /src/target/release/spq-devnet /usr/local/bin/spq-devnet
# The node with its chain on the volume; the arguments after the image's name are its further
# flags, so they are not a CMD, which they would replace. A fresh named volume takes /data's
# owner, the image's user.
VOLUME /data
EXPOSE 9000
ENTRYPOINT ["/usr/local/bin/spq-devnet", "run", "--data-dir", "/data"]
