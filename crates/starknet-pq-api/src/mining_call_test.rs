use proptest::prelude::*;
use serde_json::json;

use super::*;

fn call(method: &str, params: Vec<Value>, id: Value, is_json_rpc_2: bool) -> MiningCall {
    MiningCall {
        method: method.to_string(),
        params,
        id,
        is_json_rpc_2,
    }
}

fn refused(body: &[u8]) -> (i32, Value) {
    let not_a_call = read_call(body).unwrap_err();
    (not_a_call.error.code, not_a_call.id)
}

#[test]
fn a_call_is_read_in_each_form_pool_software_sends() {
    // JSON-RPC 2.0.
    assert_eq!(
        read_call(br#"{"jsonrpc":"2.0","id":7,"method":"createauxblock","params":["aa"]}"#),
        Ok(call("createauxblock", vec![json!("aa")], json!(7), true))
    );
    // Bitcoin Core's own clients.
    assert_eq!(
        read_call(br#"{"jsonrpc":"1.0","id":"curl","method":"submitauxblock","params":["h","p"]}"#),
        Ok(call(
            "submitauxblock",
            vec![json!("h"), json!("p")],
            json!("curl"),
            false
        ))
    );
    // No version member, the members in another order, an id that is an object.
    assert_eq!(
        read_call(br#"{"params":[1,null,{"a":[]}],"method":"m","id":{"n":1}}"#),
        Ok(call(
            "m",
            vec![json!(1), Value::Null, json!({"a": []})],
            json!({"n": 1}),
            false
        ))
    );
    // A version that is neither, or not a string, is no version.
    assert_eq!(
        read_call(br#"{"jsonrpc":2.0,"method":"m","id":1}"#),
        Ok(call("m", vec![], json!(1), false))
    );
    assert_eq!(
        read_call(br#"{"jsonrpc":"3.0","method":"m","id":1}"#),
        Ok(call("m", vec![], json!(1), false))
    );
}

#[test]
fn a_call_without_parameters_or_an_id_has_none() {
    assert_eq!(
        read_call(br#"{"method":"m"}"#),
        Ok(call("m", vec![], Value::Null, false))
    );
    assert_eq!(
        read_call(br#"{"method":"m","params":null,"id":null}"#),
        Ok(call("m", vec![], Value::Null, false))
    );
    assert_eq!(
        read_call(br#"{"method":"m","params":[]}"#),
        Ok(call("m", vec![], Value::Null, false))
    );
}

#[test]
fn what_is_not_json_is_a_parse_error() {
    for body in [
        &b""[..],
        b"createauxblock",
        b"{",
        br#"{"method":"m""#,
        br#"{"method":"m"} trailing"#,
        b"\xff\xfe",
    ] {
        assert_eq!(refused(body), (PARSE_ERROR, Value::Null), "{body:?}");
    }
}

#[test]
fn json_that_is_neither_an_object_nor_an_array_is_a_parse_error() {
    for body in [&b"null"[..], b"1", br#""createauxblock""#, b"true"] {
        assert_eq!(refused(body), (PARSE_ERROR, Value::Null), "{body:?}");
    }
}

#[test]
fn a_number_too_large_for_a_double_is_a_parse_error_and_one_too_small_is_zero() {
    assert_eq!(
        refused(br#"{"id":1e999,"method":"m"}"#),
        (PARSE_ERROR, Value::Null)
    );
    assert_eq!(
        read_call(br#"{"id":1e-999,"method":"m"}"#),
        Ok(call("m", vec![], json!(0.0), false))
    );
}

/// A call whose one parameter is `depth` arrays, one inside the other.
fn call_nested(depth: usize) -> Vec<u8> {
    format!(
        r#"{{"id":1,"method":"m","params":[{}{}]}}"#,
        "[".repeat(depth),
        "]".repeat(depth)
    )
    .into_bytes()
}

#[test]
fn a_body_nested_128_deep_is_a_parse_error() {
    // The object and the list of parameters are two levels: with 125 more the body is 127
    // deep, the deepest read.
    let deepest = read_call(&call_nested(125)).unwrap();
    assert_eq!(deepest.params.len(), 1);
    assert_eq!(refused(&call_nested(126)), (PARSE_ERROR, Value::Null));
    // However deep, it is refused and not read.
    assert_eq!(refused(&call_nested(100_000)), (PARSE_ERROR, Value::Null));
}

#[test]
fn json_that_is_not_one_call_is_an_invalid_request() {
    // A batch, even an empty one or one of one call.
    for body in [&b"[]"[..], br#"[{"method":"m","id":1}]"#] {
        assert_eq!(refused(body), (INVALID_REQUEST, Value::Null), "{body:?}");
    }
    // An object that is no call keeps its id for the answer.
    assert_eq!(
        refused(br#"{"jsonrpc":"2.0","id":3}"#),
        (INVALID_REQUEST, json!(3))
    );
    assert_eq!(
        refused(br#"{"id":"x","method":5}"#),
        (INVALID_REQUEST, json!("x"))
    );
    assert_eq!(
        refused(br#"{"id":4,"method":null}"#),
        (INVALID_REQUEST, json!(4))
    );
    // Parameters by name are not taken.
    assert_eq!(
        refused(br#"{"id":5,"method":"m","params":{"address":"aa"}}"#),
        (INVALID_REQUEST, json!(5))
    );
    assert_eq!(
        refused(br#"{"id":6,"method":"m","params":"aa"}"#),
        (INVALID_REQUEST, json!(6))
    );
    assert_eq!(
        read_call(b"[]").unwrap_err().error.message,
        "batches are not served: send one call in a request"
    );
}

/// The status and the JSON of an answer.
fn answered(id: Value, is_json_rpc_2: bool, outcome: Result<Value, CallError>) -> (u16, Value) {
    let (status, body) = answer(id, is_json_rpc_2, outcome);
    (status, serde_json::from_slice(&body).unwrap())
}

#[test]
fn an_answer_always_has_its_three_members() {
    assert_eq!(
        answered(json!(7), false, Ok(json!({"hash": "aa"}))),
        (
            200,
            json!({"result": {"hash": "aa"}, "error": null, "id": 7})
        )
    );
    assert_eq!(
        answered(json!("curl"), true, Ok(json!(true))),
        (
            200,
            json!({"result": true, "error": null, "id": "curl", "jsonrpc": "2.0"})
        )
    );
    // A result that is `null` is still a result.
    assert_eq!(
        answered(Value::Null, false, Ok(Value::Null)),
        (200, json!({"result": null, "error": null, "id": null}))
    );
    assert_eq!(
        answered(json!(1), false, Err(CallError::new(-8, "unknown block"))),
        (
            500,
            json!({"result": null, "error": {"code": -8, "message": "unknown block"}, "id": 1})
        )
    );
    // The error of a call that says it is JSON-RPC 2.0 is told so too.
    assert_eq!(
        answered(json!(1), true, Err(CallError::new(-8, "x"))),
        (
            200,
            json!({"result": null, "error": {"code": -8, "message": "x"}, "id": 1, "jsonrpc": "2.0"})
        )
    );
    // The members are there as `null`, not left out.
    let (_status, body) = answer(json!(1), true, Ok(json!(true)));
    let body = String::from_utf8(body).unwrap();
    assert!(body.contains(r#""error":null"#), "{body}");
    let (_status, body) = answer(json!(1), true, Err(CallError::new(-8, "x")));
    let body = String::from_utf8(body).unwrap();
    assert!(body.contains(r#""result":null"#), "{body}");
}

#[test]
fn the_status_of_an_error_is_bitcoin_cores() {
    let status =
        |code, is_json_rpc_2| answer(Value::Null, is_json_rpc_2, Err(CallError::new(code, ""))).0;
    assert_eq!(status(METHOD_NOT_FOUND, false), 404);
    assert_eq!(status(INVALID_REQUEST, false), 400);
    assert_eq!(status(PARSE_ERROR, false), 500);
    assert_eq!(status(-32_602, false), 500);
    assert_eq!(status(-8, false), 500);
    assert_eq!(status(-10, false), 500);
    // A request that says it is JSON-RPC 2.0 is answered 200 whatever the error.
    for code in [METHOD_NOT_FOUND, INVALID_REQUEST, PARSE_ERROR, -8] {
        assert_eq!(status(code, true), 200);
    }
}

/// Any JSON value, a few levels deep.
fn any_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        ".{0,12}".prop_map(Value::from),
    ];
    leaf.prop_recursive(3, 24, 4, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(Value::from),
            prop::collection::btree_map("[a-z]{0,4}", inner, 0..4)
                .prop_map(|members| Value::Object(members.into_iter().collect())),
        ]
    })
}

proptest! {
    #[test]
    fn a_call_that_is_written_is_the_call_that_is_read(
        method in ".{0,16}",
        params in prop::collection::vec(any_json(), 0..4),
        id in any_json(),
        version in prop_oneof![Just(None), Just(Some("1.0")), Just(Some("2.0"))],
    ) {
        let mut request = json!({ "method": method, "params": params, "id": id });
        if let Some(version) = version {
            request["jsonrpc"] = json!(version);
        }
        prop_assert_eq!(
            read_call(request.to_string().as_bytes()),
            Ok(call(&method, params, id, version == Some("2.0")))
        );
    }

    #[test]
    fn no_body_makes_the_reader_panic_and_an_answer_is_always_json(
        body in prop::collection::vec(any::<u8>(), 0..64),
    ) {
        let (id, is_json_rpc_2, outcome) = match read_call(&body) {
            Ok(call) => (call.id, call.is_json_rpc_2, Ok(json!(call.params))),
            Err(not_a_call) => (not_a_call.id, false, Err(not_a_call.error)),
        };
        let (_status, answer_body) = answer(id.clone(), is_json_rpc_2, outcome);
        let answered: Value = serde_json::from_slice(&answer_body).unwrap();
        let members = answered.as_object().unwrap();
        prop_assert_eq!(members.len(), if is_json_rpc_2 { 4 } else { 3 });
        prop_assert_eq!(&members["id"], &id);
        prop_assert!(members["result"].is_null() || members["error"].is_null());
    }
}
