use serde_json::json;

use super::*;

fn code(outcome: Result<Value, CallError>) -> i32 {
    outcome.unwrap_err().code
}

#[test]
fn help_without_a_command_lists_every_method_under_its_category() {
    let listing = "== Control ==\n\
                   help ( \"command\" )\n\
                   \n\
                   == Mining ==\n\
                   createauxblock \"address\"\n\
                   submitauxblock \"hash\" \"auxpow\"\n\
                   \n\
                   == Network ==\n\
                   getnetworkinfo";
    assert_eq!(help(&SERVED_METHODS, &[]), Ok(json!(listing)));
    // An empty command is no command, as in Bitcoin Core.
    assert_eq!(help(&SERVED_METHODS, &[json!("")]), Ok(json!(listing)));
}

#[test]
fn the_methods_are_listed_by_category_and_then_by_name() {
    let listed: Vec<(&str, &str)> = SERVED_METHODS
        .iter()
        .map(|method| (method.category, method.name))
        .collect();
    let mut sorted = listed.clone();
    sorted.sort_unstable();
    assert_eq!(listed, sorted);
    // A usage line starts with the method's name, which is what a caller searches for.
    for method in SERVED_METHODS {
        assert_eq!(method.usage.split(' ').next(), Some(method.name));
    }
}

#[test]
fn help_with_a_method_answers_its_usage_and_what_it_does() {
    assert_eq!(
        help(&SERVED_METHODS, &[json!("createauxblock")]),
        Ok(json!(
            "createauxblock \"address\"\n\n\
             Creates a new block and returns information required to merge-mine it."
        ))
    );
    assert_eq!(
        help(&SERVED_METHODS, &[json!("submitauxblock")]),
        Ok(json!(
            "submitauxblock \"hash\" \"auxpow\"\n\n\
             Submits a solved auxpow for a block that was previously created by \
             'createauxblock'."
        ))
    );
    assert_eq!(
        help(&SERVED_METHODS, &[json!("getnetworkinfo")]),
        Ok(json!(
            "getnetworkinfo\n\n\
             Returns an object containing various state info regarding P2P networking."
        ))
    );
    assert_eq!(
        help(&SERVED_METHODS, &[json!("help")]),
        Ok(json!(
            "help ( \"command\" )\n\n\
             List all commands, or get help for a specified command."
        ))
    );
}

#[test]
fn help_with_a_name_the_port_does_not_serve_answers_that_and_is_no_error() {
    for unknown in ["getauxblock", "Help", "createauxblock ", "== Mining =="] {
        assert_eq!(
            help(&SERVED_METHODS, &[json!(unknown)]),
            Ok(json!(format!("help: unknown command: {unknown}")))
        );
    }
}

#[test]
fn help_refuses_a_command_that_is_not_a_string_and_more_than_one() {
    for not_a_string in [
        json!(1),
        json!(null),
        json!(true),
        json!(["help"]),
        json!({}),
    ] {
        let refused = help(&SERVED_METHODS, core::slice::from_ref(&not_a_string));
        assert_eq!(
            refused,
            Err(CallError::new(
                -3,
                "a parameter is not a string: help ( \"command\" )"
            )),
            "{not_a_string}"
        );
    }
    let two = help(&SERVED_METHODS, &[json!("help"), json!("help")]);
    assert_eq!(two, Err(CallError::new(-1, "help ( \"command\" )")));
    assert_eq!(code(help(&SERVED_METHODS, &[json!(1), json!(2)])), -1);
}

#[test]
fn a_listing_of_no_method_is_empty() {
    assert_eq!(help(&[], &[]), Ok(json!("")));
}
