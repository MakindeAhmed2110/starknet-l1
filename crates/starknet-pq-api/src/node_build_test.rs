use super::*;

fn counts(num_inbound: usize, num_outbound: usize) -> PeerCounts {
    PeerCounts {
        num_inbound,
        num_outbound,
    }
}

fn build() -> NodeBuild {
    NodeBuild::new("spq-test", 1, 2, 3, ProtocolVersion::V1).unwrap()
}

#[test]
fn getnetworkinfo_answers_the_build_the_protocol_version_and_the_connections() {
    let answer = network_info(&build(), counts(3, 1), &[]).unwrap();
    // The answer's bytes: the six fields and no other.
    assert_eq!(
        serde_json::to_string(&answer).unwrap(),
        r#"{"connections":4,"connections_in":3,"connections_out":1,"protocolversion":1,"subversion":"/spq-test:1.2.3/","version":10203}"#
    );
    // A node with no peer says so: pool software refuses it, which is the point of the call.
    let alone = network_info(&build(), counts(0, 0), &[]).unwrap();
    assert_eq!(alone["connections"], 0);
    assert!(alone["connections"].is_u64());
}

#[test]
fn the_connections_of_both_directions_add_up_to_connections() {
    for (num_inbound, num_outbound) in [(0, 0), (0, 5), (7, 0), (2, 9), (125, 8)] {
        let answer = network_info(&build(), counts(num_inbound, num_outbound), &[]).unwrap();
        assert_eq!(answer["connections_in"], num_inbound);
        assert_eq!(answer["connections_out"], num_outbound);
        assert_eq!(answer["connections"], num_inbound + num_outbound);
    }
}

#[test]
fn getnetworkinfo_takes_no_parameter() {
    for params in [
        vec![json!(null)],
        vec![json!("x")],
        vec![json!(1), json!(2)],
    ] {
        assert_eq!(
            network_info(&build(), counts(3, 1), &params),
            Err(CallError::new(-1, "getnetworkinfo")),
            "{params:?}"
        );
    }
}

#[test]
fn a_version_is_one_number_with_two_digits_for_the_minor_and_the_patch() {
    let numbered = |major, minor, patch| {
        NodeBuild::new("node", major, minor, patch, ProtocolVersion::V1)
            .map(|build| (build.client_version, build.subversion))
    };
    assert_eq!(numbered(0, 1, 0), Ok((100, "/node:0.1.0/".to_string())));
    assert_eq!(numbered(0, 0, 0), Ok((0, "/node:0.0.0/".to_string())));
    // The largest parts within the bound are accepted.
    assert_eq!(
        numbered(28, 99, 99),
        Ok((289_999, "/node:28.99.99/".to_string()))
    );
    assert_eq!(
        numbered(429_496, 72, 95),
        Ok((u32::MAX, "/node:429496.72.95/".to_string()))
    );
    // The first past each is refused.
    for (major, minor, patch) in [(0, 100, 0), (0, 0, 100), (429_496, 72, 96), (429_497, 0, 0)] {
        assert_eq!(
            numbered(major, minor, patch),
            Err(NodeBuildError::VersionOutOfRange {
                major,
                minor,
                patch
            })
        );
    }
    assert_eq!(
        NodeBuildError::VersionOutOfRange {
            major: 0,
            minor: 100,
            patch: 0
        }
        .to_string(),
        "the version 0.100.0 is not written as one number: a minor or patch number is above \
         99, or the major number is too large"
    );
}
