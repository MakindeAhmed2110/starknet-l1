//! The server of the mining calls (design §6.8): a port of its own, apart from the API's,
//! behind [`crate::mining_http_layer`], which admits a caller, and
//! [`crate::mining_call_service`], which answers its call. jsonrpsee carries the HTTP
//! connections alone: no request reaches its JSON-RPC service.

use std::io;
use std::sync::Arc;

use jsonrpsee::RpcModule;
use jsonrpsee::server::{Server, ServerConfig};
use tokio::net::TcpListener;
use tracing::{info, warn};

use crate::api_server::{ApiLimits, ApiServer};
use crate::mining_call_service::{MiningCallLayer, MiningCalls};
use crate::mining_credential::MiningAuth;
use crate::mining_http_layer::MiningHttpLayer;

/// Serves the mining calls on `listener` to the callers `auth` admits, answered by `calls`,
/// within `limits`: `max_connections` connections are served and as many calls answered at
/// once (the call layer counts both), and a request body is `max_request_bytes` at most. The other limits are not read:
/// there are no batches, no call verifies a signature, and an answer is as long as `calls`
/// makes it. Must be called on a tokio runtime, which the server runs on.
///
/// # Errors
///
/// The listener could not be handed to the server.
pub fn serve_mining(
    listener: TcpListener,
    auth: MiningAuth,
    calls: Arc<dyn MiningCalls>,
    limits: ApiLimits,
) -> io::Result<ApiServer> {
    let local_addr = listener.local_addr()?;
    if matches!(auth, MiningAuth::Off) {
        warn!(target: "api", %local_addr, "the mining calls are served without authentication");
    }
    // A `u32` fits a `usize` on every platform this builds for.
    let call_layer = MiningCallLayer::new(
        calls,
        usize::try_from(limits.max_connections).expect("a u32 fits a usize"),
        usize::try_from(limits.max_request_bytes).expect("a u32 fits a usize"),
    );
    // jsonrpsee's own limits are not set: it applies them, the cap on connections included,
    // in its JSON-RPC service, which no request reaches. The call layer's are the port's.
    let config = ServerConfig::builder().http_only().build();
    let server = Server::builder()
        .set_config(config)
        .set_http_middleware(
            tower::ServiceBuilder::new()
                .layer(MiningHttpLayer::new(auth))
                .layer(call_layer),
        )
        .build_from_tcp(listener.into_std()?)?;
    let server = server.start(RpcModule::new(()));
    info!(target: "api", %local_addr, "mining calls listening");
    Ok(ApiServer::new(local_addr, server))
}
