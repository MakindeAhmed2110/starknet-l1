//! The server of the mining calls (design §6.8): a port of its own, apart from the API's,
//! behind [`crate::mining_http_layer`]. It serves no method yet: an authenticated call is
//! answered "method not found".

use std::io;

use jsonrpsee::RpcModule;
use jsonrpsee::server::{BatchRequestConfig, Server, ServerConfig};
use tokio::net::TcpListener;
use tracing::{info, warn};

use crate::api_server::{ApiLimits, ApiServer};
use crate::mining_credential::MiningAuth;
use crate::mining_http_layer::MiningHttpLayer;

/// Serves the mining calls on `listener` to the callers `auth` admits, within `limits`
/// (its `max_signature_checks` is not read: no call verifies a signature). Must be called
/// on a tokio runtime, which the server runs on.
///
/// # Errors
///
/// The listener could not be handed to the server.
pub fn serve_mining(
    listener: TcpListener,
    auth: MiningAuth,
    limits: ApiLimits,
) -> io::Result<ApiServer> {
    let local_addr = listener.local_addr()?;
    if matches!(auth, MiningAuth::Off) {
        warn!(target: "api", %local_addr, "the mining calls are served without authentication");
    }
    let config = ServerConfig::builder()
        .http_only()
        .max_connections(limits.max_connections)
        .max_request_body_size(limits.max_request_bytes)
        .max_response_body_size(limits.max_response_bytes)
        .set_batch_request_config(BatchRequestConfig::Limit(limits.max_batch_calls))
        .build();
    let server = Server::builder()
        .set_config(config)
        .set_http_middleware(tower::ServiceBuilder::new().layer(MiningHttpLayer::new(auth)))
        .build_from_tcp(listener.into_std()?)?;
    let server = server.start(RpcModule::new(()));
    info!(target: "api", %local_addr, "mining calls listening");
    Ok(ApiServer::new(local_addr, server))
}
