//! Ports in a firewall that has no program of its own to manage it, only rules
//! for `nft` or `iptables`.
//!
//! The rules of the node go to the end of the list, right before everything
//! else is refused. So what the owner blocks earlier stays blocked. They carry
//! the name of the node, and nothing else is ever changed or removed. Files with
//! rules are not touched either: a service adds the rules at every start.

use std::process::Command;

use anyhow::{Context, Result, ensure};
use serde_json::Value;

use super::call;

/// A list of rules that refuses what no rule allows.
#[derive(Debug, PartialEq, Eq)]
struct Closed {
    /// Family, table and chain.
    chain: [String; 3],
    /// The rule that refuses everything, if it is not the policy.
    last: Option<u64>,
}

/// `iptables` keeps its rules in `nftables` too, but only it may change them.
fn is_of_iptables(rule: &Value) -> bool {
    let is = |key: &str, names: &[&str]| rule[key].as_str().is_some_and(|it| names.contains(&it));
    is("family", &["ip", "ip6"]) && is("table", &["filter"]) && is("chain", &["INPUT"])
}

fn refuses_everything(rule: &Value) -> bool {
    let Some(parts) = rule["expr"].as_array() else {
        return false;
    };
    let is = |part: &Value, keys: &[&str]| keys.iter().any(|key| part.get(key).is_some());
    parts.iter().any(|part| is(part, &["drop", "reject"]))
        && parts
            .iter()
            .all(|part| is(part, &["drop", "reject", "counter", "log"]))
}

/// Reads the output of `nft --json list ruleset`.
fn closed(rules: &Value) -> Vec<Closed> {
    let objects = rules["nftables"].as_array().into_iter().flatten();
    let objects: Vec<_> = objects.collect();
    let chains = objects.iter().filter_map(|object| object.get("chain"));
    let chains = chains.filter(|chain| {
        chain["hook"] == "input"
            && chain["type"] == "filter"
            && ["ip", "ip6", "inet"]
                .iter()
                .any(|it| chain["family"] == *it)
    });
    let closed = chains.filter_map(|chain| {
        let names = [&chain["family"], &chain["table"], &chain["name"]];
        let is_inside = |rule: &&Value| {
            [&rule["family"], &rule["table"], &rule["chain"]] == names && !is_of_iptables(rule)
        };
        if is_of_iptables(&serde_json::json!({
            "family": names[0], "table": names[1], "chain": names[2]
        })) {
            return None;
        }
        let mut rules = objects.iter().filter_map(|object| object.get("rule"));
        let last = rules.find(|rule| is_inside(rule) && refuses_everything(rule));
        let last = last.and_then(|rule| rule["handle"].as_u64());
        if last.is_none() && chain["policy"] != "drop" {
            return None;
        }
        let names = names.map(|name| name.as_str().unwrap_or_default().to_owned());
        Some(Closed { chain: names, last })
    });
    closed.collect()
}

/// The rules of `nftables`, or `None` if this machine does not have it.
fn nft_rules() -> Result<Option<Value>> {
    if Command::new("nft").arg("--version").output().is_err() {
        return Ok(None);
    }
    let text = call("nft", &["--json", "list", "ruleset"])?;
    if text.trim().is_empty() {
        return Ok(None);
    }
    Ok(Some(
        serde_json::from_str(&text).context("the output of nft")?,
    ))
}

/// The rules of one of the `iptables` for incoming connections.
fn iptables_rules(program: &str) -> Option<String> {
    call(program, &["-w", "-S", "INPUT"]).ok()
}

/// Whether these rules refuse what no rule allows, and the number of the rule
/// that does, if it is not the policy.
fn iptables_closed(rules: &str) -> Option<Option<usize>> {
    let mut lines = rules.lines().filter(|line| line.starts_with("-A INPUT"));
    let last = lines.position(|line| {
        let rest = line.trim_start_matches("-A INPUT").trim();
        rest == "-j DROP" || rest == "-j REJECT" || rest.starts_with("-j REJECT --reject-with ")
    });
    let is_policy = rules.lines().any(|line| line == "-P INPUT DROP");
    (last.is_some() || is_policy).then_some(last.map(|index| index + 1))
}

const IPTABLES: [&str; 2] = ["iptables", "ip6tables"];

/// Whether this machine has a firewall that this module can open.
pub fn is_closed() -> bool {
    let of_nft = nft_rules().ok().flatten();
    of_nft.is_some_and(|rules| !closed(&rules).is_empty())
        || IPTABLES.iter().any(|program| {
            iptables_rules(program).is_some_and(|rules| iptables_closed(&rules).is_some())
        })
}

/// Lets others reach these ports. `mark` names the rules.
pub fn open(mark: &str, tcp: &[u16], udp: Option<u16>) -> Result<()> {
    close(mark)?;
    let ports = tcp.iter().map(|port| ("tcp", port.to_string()));
    let ports = ports.chain(udp.map(|port| ("udp", port.to_string())));
    let ports: Vec<_> = ports.collect();
    if let Some(rules) = nft_rules()? {
        let comment = format!("\"{mark}\"");
        for Closed { chain, last } in closed(&rules) {
            let [family, table, chain] = chain.each_ref().map(String::as_str);
            let last = last.map(|handle| handle.to_string());
            for (protocol, port) in &ports {
                let mut command = match &last {
                    Some(last) => vec!["insert", "rule", family, table, chain, "position", last],
                    None => vec!["add", "rule", family, table, chain],
                };
                command.extend([protocol, "dport", port, "accept", "comment", &comment]);
                call("nft", &command)?;
            }
        }
    }
    for program in IPTABLES {
        let Some(last) = iptables_rules(program).and_then(|rules| iptables_closed(&rules)) else {
            continue;
        };
        let last = last.map(|number| number.to_string());
        for (protocol, port) in &ports {
            let mut command = match &last {
                Some(last) => vec!["-w", "-I", "INPUT", last],
                None => vec!["-w", "-A", "INPUT"],
            };
            command.extend(["-p", protocol, "--dport", port]);
            command.extend(["-m", "comment", "--comment", mark, "-j", "ACCEPT"]);
            call(program, &command)?;
        }
    }
    Ok(())
}

/// Removes the rules with this name.
pub fn close(mark: &str) -> Result<()> {
    if let Some(rules) = nft_rules()? {
        let objects = rules["nftables"].as_array().into_iter().flatten();
        let rules = objects.filter_map(|object| object.get("rule"));
        for rule in rules.filter(|rule| rule["comment"] == mark && !is_of_iptables(rule)) {
            let text = |key: &str| rule[key].as_str().context("a rule without a name");
            let handle = rule["handle"].as_u64().context("a rule without a handle")?;
            let handle = handle.to_string();
            let place = [text("family")?, text("table")?, text("chain")?];
            let command = [&["delete", "rule"], &place[..], &["handle", &handle]].concat();
            call("nft", &command)?;
        }
    }
    for program in IPTABLES {
        // The numbers change with every rule that goes.
        while let Some(rules) = iptables_rules(program)
            && let Some(number) = marked(&rules, mark)
        {
            call(program, &["-w", "-D", "INPUT", &number.to_string()])?;
        }
    }
    Ok(())
}

/// The number of the first rule with this name.
fn marked(rules: &str, mark: &str) -> Option<usize> {
    let mut lines = rules.lines().filter(|line| line.starts_with("-A INPUT"));
    let index = lines.position(|line| {
        let mut words = line.split(' ').skip_while(|word| *word != "--comment");
        words
            .nth(1)
            .is_some_and(|word| word.trim_matches('"') == mark)
    });
    index.map(|index| index + 1)
}

/// The system starts this before the node, and again when the rules are loaded
/// again. `node` is the name of its service.
pub fn unit(node: &str, program: &str, root: &str) -> Result<String> {
    ensure!(!node.contains(char::is_whitespace), "the name of the node");
    Ok(format!(
        "[Unit]\n\
         Description=Ports of the Crustline node in the firewall\n\
         After=nftables.service netfilter-persistent.service iptables.service ip6tables.service\n\
         PartOf=nftables.service netfilter-persistent.service iptables.service ip6tables.service\n\
         ReloadPropagatedFrom=nftables.service netfilter-persistent.service iptables.service \
         ip6tables.service\n\
         \n\
         [Service]\n\
         Type=oneshot\n\
         RemainAfterExit=yes\n\
         ExecStart={program} --root {root} firewall on\n\
         ExecReload={program} --root {root} firewall on\n\
         ExecStop={program} --root {root} firewall off\n\
         LockPersonality=yes\n\
         NoNewPrivileges=yes\n\
         PrivateTmp=yes\n\
         ProtectControlGroups=yes\n\
         ProtectHome=yes\n\
         ProtectSystem=full\n\
         \n\
         [Install]\n\
         WantedBy=multi-user.target\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_list_that_refuses_the_rest_is_closed() {
        let chain = |table: &str, name: &str, policy: &str| {
            serde_json::json!({"chain": {"family": "inet", "table": table, "name": name,
                "type": "filter", "hook": "input", "policy": policy}})
        };
        let rule = |table: &str, handle: u64, expr: Value| {
            serde_json::json!({"rule": {"family": "inet", "table": table, "chain": "input",
                "handle": handle, "expr": expr}})
        };
        let one_port = serde_json::json!([{"match": {}}, {"drop": null}]);
        let everything = serde_json::json!([{"counter": {}}, {"reject": {}}]);
        let rules = serde_json::json!({"nftables": [
            {"metainfo": {}},
            chain("open", "input", "accept"),
            rule("open", 1, one_port),
            chain("policy", "input", "drop"),
            chain("last", "input", "accept"),
            rule("last", 7, everything),
        ]});
        let found = closed(&rules);
        let found: Vec<_> = found
            .iter()
            .map(|it| (it.chain[1].as_str(), it.last))
            .collect();
        assert_eq!(found, [("policy", None), ("last", Some(7))]);
    }

    #[test]
    fn the_output_of_iptables_is_understood() {
        let open = "-P INPUT ACCEPT\n-A INPUT -s 192.0.2.7/32 -j DROP\n";
        assert_eq!(iptables_closed(open), None);
        assert_eq!(iptables_closed("-P INPUT DROP\n"), Some(None));
        let rules = "-P INPUT ACCEPT\n\
            -A INPUT -p tcp -m comment --comment \"crustline-2\" -j ACCEPT\n\
            -A INPUT -p tcp -m comment --comment crustline -j ACCEPT\n\
            -A INPUT -j REJECT --reject-with icmp-port-unreachable\n";
        assert_eq!(iptables_closed(rules), Some(Some(3)));
        assert_eq!(marked(rules, "crustline"), Some(2));
        assert_eq!(marked(rules, "crustline-2"), Some(1));
        assert_eq!(marked(rules, "crustline-3"), None);
    }
}
