use starknet_pq_p2p::units::Height;

use super::*;

fn state(head_height: u64, synced: bool, num_peers: usize) -> SyncState {
    SyncState {
        head_height: Height(head_height),
        synced,
        head_is_best_stored_block: true,
        has_pool_peer: num_peers > 0,
        num_peers,
    }
}

#[test]
fn readiness_requires_sync_the_best_stored_head_and_a_pool_peer() {
    assert!(is_healthy(&state(10, true, 3)));
    assert!(!is_healthy(&state(10, false, 3)));
    assert!(!is_healthy(&state(0, true, 0)));
    let observers_only = SyncState {
        has_pool_peer: false,
        ..state(10, true, 3)
    };
    assert!(!is_healthy(&observers_only));
    assert_eq!(HealthBody::new(&observers_only).status, "no_pool_peer");
    // A head behind local storage is unhealthy regardless of peer sync.
    for synced in [true, false] {
        let behind_its_storage = SyncState {
            head_is_best_stored_block: false,
            ..state(10, synced, 3)
        };
        assert!(!is_healthy(&behind_its_storage));
    }
}

#[test]
fn the_health_body_names_the_head_height_the_peers_and_why_a_node_is_not_healthy() {
    assert_eq!(
        serde_json::to_value(HealthBody::new(&state(8, true, 3))).unwrap(),
        serde_json::json!({"status": "ok", "head_height": "8", "peers": 3})
    );
    assert_eq!(
        serde_json::to_value(HealthBody::new(&state(1, false, 2))).unwrap(),
        serde_json::json!({"status": "syncing", "head_height": "1", "peers": 2})
    );
    // No sync runs, and the head is behind a block the node stores.
    let head_behind = SyncState {
        head_is_best_stored_block: false,
        ..state(5, true, 0)
    };
    assert_eq!(
        serde_json::to_value(HealthBody::new(&head_behind)).unwrap(),
        serde_json::json!({"status": "head_behind", "head_height": "5", "peers": 0})
    );
    // Both at once: a sync is named first.
    let both = SyncState {
        head_is_best_stored_block: false,
        ..state(5, false, 1)
    };
    assert_eq!(HealthBody::new(&both).status, "syncing");
}

#[test]
fn the_status_is_ok_exactly_when_the_node_is_healthy() {
    for synced in [true, false] {
        for head_is_best_stored_block in [true, false] {
            let state = SyncState {
                head_is_best_stored_block,
                ..state(3, synced, 1)
            };
            assert_eq!(
                HealthBody::new(&state).status == STATUS_OK,
                is_healthy(&state),
                "synced={synced} head_is_best_stored_block={head_is_best_stored_block}"
            );
        }
    }
}

#[test]
fn the_preflight_allows_any_origin_to_post_json() {
    let preflight = preflight();
    assert_eq!(preflight.status(), StatusCode::NO_CONTENT);
    let header = |name| preflight.headers().get(name).unwrap().to_str().unwrap();
    assert_eq!(header(ACCESS_CONTROL_ALLOW_ORIGIN), "*");
    assert_eq!(header(ACCESS_CONTROL_ALLOW_METHODS), "POST, GET, OPTIONS");
    assert_eq!(header(ACCESS_CONTROL_ALLOW_HEADERS), "content-type");
    assert_eq!(header(ACCESS_CONTROL_MAX_AGE), "86400");
}

#[test]
fn a_refused_method_names_the_allowed_ones() {
    let refused = method_not_allowed("POST, OPTIONS");
    assert_eq!(refused.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(refused.headers().get(ALLOW).unwrap(), "POST, OPTIONS");
    assert_eq!(
        refused.headers().get(ACCESS_CONTROL_ALLOW_ORIGIN).unwrap(),
        "*"
    );
}

#[test]
fn a_stopped_node_answers_a_status_and_nothing_else() {
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(STOPPED_BODY).unwrap(),
        serde_json::json!({"status": "stopped"})
    );
}
