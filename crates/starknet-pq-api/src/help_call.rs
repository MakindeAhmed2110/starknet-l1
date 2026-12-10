//! `help` on the mining port: the methods the port serves, as Bitcoin Core's `help` lists
//! its own (`CRPCTable::help` in its `rpc/server.cpp`), so pool software that asks a node
//! which calls it has finds `createauxblock` and `submitauxblock`.

use serde_json::Value;

use crate::mining_call::CallError;
use crate::node_build::GET_NETWORK_INFO_USAGE;

/// Another number of parameters than `help` takes (Bitcoin Core's `RPC_MISC_ERROR`).
const WRONG_PARAMS: i32 = -1;
/// A parameter that is not a string (`RPC_TYPE_ERROR`).
const TYPE_ERROR: i32 = -3;

/// One method the port serves, as `help` tells of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServedMethod {
    /// The category `help` lists the method under; Bitcoin Core's and Namecoin Core's own
    /// for a method of this name.
    pub category: &'static str,
    /// The method's name.
    pub name: &'static str,
    /// The name and the parameters, as Bitcoin Core writes a usage line: a string in
    /// quotes, an optional parameter in parentheses.
    pub usage: &'static str,
    /// What the method does, in a sentence.
    pub description: &'static str,
}

/// The usage line of `help`.
pub const HELP_USAGE: &str = "help ( \"command\" )";

/// Every method the port serves, in the order `help` lists them: by category, then by name.
pub const SERVED_METHODS: [ServedMethod; 4] = [
    ServedMethod {
        category: "Control",
        name: "help",
        usage: HELP_USAGE,
        description: "List all commands, or get help for a specified command.",
    },
    ServedMethod {
        category: "Mining",
        name: "createauxblock",
        usage: "createauxblock \"address\"",
        description: "Creates a new block and returns information required to merge-mine it.",
    },
    ServedMethod {
        category: "Mining",
        name: "submitauxblock",
        usage: "submitauxblock \"hash\" \"auxpow\"",
        description: "Submits a solved auxpow for a block that was previously created by \
                      'createauxblock'.",
    },
    ServedMethod {
        category: "Network",
        name: "getnetworkinfo",
        usage: GET_NETWORK_INFO_USAGE,
        description: "Returns an object containing various state info regarding P2P networking.",
    },
];

/// The answer to `help` with `params`, a string. With no parameter or an empty one, every
/// method of `methods`: a `== Category ==` line before the usage lines of each category and
/// an empty line between two categories. With a method's name, its usage line, an empty line
/// and its description. With any other name, `help: unknown command: ` and the name, which
/// is an answer and no error, as Bitcoin Core's is. No answer ends with a line break.
///
/// # Errors
///
/// -1 with the usage of `help` for more than one parameter, and -3 for a parameter that is
/// not a string.
pub fn help(methods: &[ServedMethod], params: &[Value]) -> Result<Value, CallError> {
    let command = match params {
        [] => "",
        [command] => command.as_str().ok_or_else(|| {
            CallError::new(
                TYPE_ERROR,
                format!("a parameter is not a string: {HELP_USAGE}"),
            )
        })?,
        _ => return Err(CallError::new(WRONG_PARAMS, HELP_USAGE)),
    };
    if command.is_empty() {
        return Ok(Value::String(listing(methods)));
    }
    let text = methods
        .iter()
        .find(|method| method.name == command)
        .map_or_else(
            || format!("help: unknown command: {command}"),
            |method| format!("{}\n\n{}", method.usage, method.description),
        );
    Ok(Value::String(text))
}

/// The usage line of every method of `methods` under its category.
fn listing(methods: &[ServedMethod]) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut category = None;
    for method in methods {
        if category != Some(method.category) {
            if category.is_some() {
                lines.push(String::new());
            }
            category = Some(method.category);
            lines.push(format!("== {} ==", method.category));
        }
        lines.push(method.usage.to_string());
    }
    lines.join("\n")
}

#[cfg(test)]
#[path = "help_call_test.rs"]
mod help_call_test;
