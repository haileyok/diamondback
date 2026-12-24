#!/usr/bin/env python3
"""The same as mutants.py for accounts of automated agents (crates/server/src/agents.rt): plants one mistake at a time, and shows which test in tools/surface/tests/src/accounts/agents.rs notices.

    makers.py [NAME..]      all, or those whose name or file has one of these in it
"""

import sys

import mutants

AGENTS, SIGNUP, MAIL = "crates/server/src/agents.rt", "crates/server/src/signup.rt", "crates/server/src/mail.rt"
SERVICE, ADDRESS, WARNINGS = "crates/server/src/service.rt", "crates/server/src/address.rt", "crates/server/src/warnings.rt"

# name, file, and pairs of what is there and what is there instead
MUTANTS = [
    ("anybody makes agents", AGENTS, "    if !config.agent_principals.contains(&did) {", "    if false && !config.agent_principals.contains(&did) {"),
    ("an agent makes agents", AGENTS, "    if is_one(&principal)? {", "    if false && is_one(&principal)? {"),
    ("who is off makes agents", AGENTS, "account::if_usable(account::own(turn, &did)?, true)?", "account::if_usable(account::own(turn, &did)?, false)?"),
    ("an app needs no word about the method", AGENTS, "    turn.who.ask(&Need::Rpc { method: CREATE, service: &config.did })?;\n", ""),
    ("an app needs no word about the record", AGENTS, "    turn.who.ask(&Need::Write { action: Action::Create, collection: ENDORSEMENT })?;\n", ""),
    ("an app needn't name the method", "crates/oauth/src/need.rt", "        (Scope::Generic, Need::Rpc { method, .. }) if *method == CREATE_AGENT => false,\n", ""),
    ("no mark", AGENTS, "    batch.meta.push((number, rows::AGENT_OF.to_vec(), Some(rows::agent_of(&did))));\n", ""),
    ("the mark names the agent", AGENTS, "Some(rows::agent_of(&did))", "Some(rows::agent_of(&agent))"),
    ("the DID says nothing", AGENTS, '&[format!("{}{}", DECLARATION, did)]', "&[]"),
    ("the caller says whose it is", AGENTS, '&[format!("{}{}", DECLARATION, did)]', '&[format!("{}{}", DECLARATION, given(turn, "principal")?.unwrap_or(did.clone()))]'),
    ("no limit", AGENTS, ' != [1] {\n', ' == [9] {\n'),
    ("the limit goes off with the others", "crates/server/src/limits.rt", '        !self.add(&format!("agents of {}", principal), 1, most, HOUR, now).is_over', '        self.may_count(&format!("agents of {}", principal), 1, most, HOUR, now)'),
    ("a name of somebody else's", AGENTS, "    if !turn.hold(key.clone()) || turn.root.meta(&key)?.is_some() {", "    if !turn.hold(key.clone()) {"),
    ("two at once with one name", AGENTS, "    if !turn.hold(key.clone()) || turn.root.meta(&key)?.is_some() {", "    if turn.root.meta(&key)?.is_some() {"),
    ("a handle anywhere", AGENTS, " || !config.handle_domains.iter().any(|domain| handle.ends_with(domain.as_str()))", ""),
    ("any recovery key", AGENTS, "    signup::check_recovery(turn, recovery.as_deref())?;\n", ""),
    ("the recovery key is forgotten", AGENTS, "(&signing, &kem), recovery.as_deref())?", "(&signing, &kem), None)?"),
    ("an agent changes its identity", AGENTS, '        name if name.starts_with("com.atproto.identity.") => "their identity",\n', ""),
    ("one method of it is forgotten", AGENTS, 'name.starts_with("com.atproto.identity.") =>', 'name.starts_with("com.atproto.identity.") && !name.ends_with("submitPlcOperation") =>'),
    ("an agent changes its address", AGENTS, '        "com.atproto.server.requestEmailUpdate" | "com.atproto.server.updateEmail" => "their email address",\n', ""),
    ("an app of an agent's may", AGENTS, "(Who::User { did, .. } | Who::App(crate::oauth::App { did, .. }))", "Who::User { did, .. }"),
    ("an agent moves away", SERVICE, " && agents::is_one(&found)? {", " && agents::is_one(&found)? && false {"),
    ("with a token for all methods", SERVICE, "method.is_none_or(|method: &str|", "method.is_some_and(|method: &str|"),
    ("in capitals", SERVICE, "method.eq_ignore_ascii_case(CREATE_ACCOUNT)) && agents", "method == CREATE_ACCOUNT) && agents"),
    ("an address like an agent's", "crates/server/src/email.rt", " && !is_of_agents(domain)", ""),
    ("one below that", "crates/server/src/email.rt", " || front.ends_with('.')", ""),
    ("the operator gives an agent an address", ADDRESS, "    if agents::is_one(&found)? {", "    if false && agents::is_one(&found)? {"),
    ("a code goes to an agent", MAIL, "    no_agent(found)?;\n", ""),
    ("the operator's mail goes to an agent", MAIL, "    no_agent(&found)?;\n", ""),
    ("a warning goes to an agent", WARNINGS, "    if matches!(view.meta(rows::AGENT_OF), Ok(Some(_))) {", "    if false && matches!(view.meta(rows::AGENT_OF), Ok(Some(_))) {"),
    ("many at once", AGENTS, "    wait_for_turn(turn, &did)?;\n", ""),
    ("all principals in one line", AGENTS, '&format!("agents of {}", principal)', '"agents"'),
    ("whoever waits long enough is refused", "crates/server/src/job.rt", "if self.asked.route.nsid == agents::CREATE {", "if false && self.asked.route.nsid == agents::CREATE {"),
    ("the principal's writes end a DID", AGENTS, "if turn.conflicts < TRIES {", "if turn.conflicts < 9 * TRIES {"),
    ("it gives up on the record at once", AGENTS, "const TRIES: u32 = 30;", "const TRIES: u32 = 3;"),
    ("an agent gets a YubiKey", "crates/server/src/oauth/touches.rt", "    if agents::is_one(&found)? {", "    if false && agents::is_one(&found)? {"),
    ("no record", AGENTS, "            batch.commits.extend(more.commits);\n", ""),
    ("others don't hear of the record", AGENTS, "            batch.events.extend(more.events);\n", ""),
    ("a full repository ends it all", AGENTS, "        Err(Stop::Fault(fault) | Stop::Late(fault, _)) => {", "        Err(Stop::Fault(fault) | Stop::Late(fault, _)) if fault.status == 1 => {"),
    ("a new account has the principal's DID", SIGNUP, "batch.accounts.push((number, did.to_string()));", "batch.accounts.push((number + 1, did.to_string()));"),
    ("nothing is off", "crates/server/src/drive.rt", " || is_of_agents(name) && config.agent_principals.is_empty()", ""),
]

if __name__ == "__main__":
    sys.exit(mutants.main(MUTANTS, "accounts::agents"))
