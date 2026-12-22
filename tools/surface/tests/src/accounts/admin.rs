//! What the operator sees of accounts and does with them, and that nobody else can.

use super::invites::{invite_at, used};
use super::service::key;
use super::sessions::{account, app_password, go, number_of, sign_in};
use super::steps::{Act, Stranger, change, rows, walk};
use crate::world::{Ask, Reply, World, now_ms, service};

const INFO: &str = "com.atproto.admin.getAccountInfo";
const INFOS: &str = "com.atproto.admin.getAccountInfos";
const SUBJECT: &str = "com.atproto.admin.getSubjectStatus";
/// The moderation service may use all but these. They give an account to somebody else, or end it.
const OPERATORS: [&str; 5] = ["deleteAccount", "updateAccountEmail", "updateAccountHandle", "updateAccountPassword", "updateAccountSigningKey"];

/// A good request for each of the operator's methods, about this account.
fn requests(world: &World, did: &str) -> Vec<Ask> {
    let say = |method: &str, body: String| Ask::post(&format!("com.atproto.admin.{method}"), &body).admin();
    let about = format!("did={did}");
    let key = world.ask(&Ask::post("com.atproto.server.reserveSigningKey", &format!(r#"{{"did":"{did}"}}"#))).ok().at("signingKey");
    vec![
        Ask::get(INFO, &about),
        Ask::get(INFOS, &format!("dids={did}")),
        Ask::get("com.atproto.admin.getInviteCodes", ""),
        Ask::get(SUBJECT, &about),
        say("disableAccountInvites", format!(r#"{{"account":"{did}"}}"#)),
        say("enableAccountInvites", format!(r#"{{"account":"{did}"}}"#)),
        say("disableInviteCodes", r#"{"codes":["door"]}"#.into()),
        say("sendEmail", format!(r#"{{"recipientDid":"{did}","senderDid":"{did}","content":"a"}}"#)),
        say("updateAccountEmail", format!(r#"{{"account":"{did}","email":"alice2@example.com"}}"#)),
        say("updateAccountHandle", format!(r#"{{"did":"{did}","handle":"alice2.pds.test"}}"#)),
        say("updateAccountPassword", format!(r#"{{"did":"{did}","password":"alice-pass-2"}}"#)),
        say("updateAccountSigningKey", format!(r#"{{"did":"{did}","signingKey":"{key}"}}"#)),
        super::status::order(did, r#""takedown":{"applied":true,"ref":"case 7"}"#),
        say("deleteAccount", format!(r#"{{"did":"{did}"}}"#)),
    ]
}

fn is_operators(ask: &Ask) -> bool {
    OPERATORS.contains(&ask.nsid.trim_start_matches("com.atproto.admin."))
}

/// The same request with other credentials.
fn with(ask: &Ask, header: Option<&str>) -> Ask {
    let mut ask = ask.clone();
    ask.headers.retain(|header| header.0 != "Authorization");
    match header {
        Some(header) => ask.header("Authorization", header),
        None => ask,
    }
}

fn basic(name: &str, password: &str) -> String {
    format!("Basic {}", encoding::base64_encode(format!("{name}:{password}").as_bytes()))
}

type Everything = (Vec<(String, Vec<u8>)>, Vec<(String, Vec<u8>)>, usize, usize);

/// All that a request could have changed.
fn everything(world: &World, number: u32) -> Everything {
    (rows(world, 0, ""), rows(world, number, ""), world.events().len(), world.net.lock().unwrap().mails.len())
}

#[test]
fn nobody_but_the_operator() {
    let mut world = World::new();
    let mods = Stranger::new(&world, "moderation");
    std::sync::Arc::get_mut(&mut world.server).unwrap().config.moderation = Some(service(&mods.did));
    let made = account(&world, "alice");
    let did = made.at("did");
    invite_at(&world, "door", 2, false, "admin", 1);
    app_password(&world, &did, "plain", "aaaa-bbbb-cccc-dddd", false);
    app_password(&world, &did, "privileged", "eeee-ffff-gggg-hhhh", true);
    let session = |password: &str| go(&world, &sign_in("alice.pds.test", password)).ok().at("accessJwt");
    let (plain, privileged) = (session("aaaa-bbbb-cccc-dddd"), session("eeee-ffff-gggg-hhhh"));
    let stranger = Stranger::resident(&world, "stranger");

    let all = requests(&world, &did);
    let ours: Vec<&str> = server::ROUTES.iter().map(|route| route.nsid).filter(|nsid| nsid.starts_with("com.atproto.admin.")).collect();
    let mut asked: Vec<&str> = all.iter().map(|ask| ask.nsid.as_str()).collect();
    asked.sort();
    assert_eq!(asked, ours);
    let before = everything(&world, number_of(&world, &made));
    for ask in &all {
        let nsid = ask.nsid.as_str();
        // One that she has for exactly this, as another server could have made it for her. We make none for sendEmail.
        let now = now_ms() / 1000;
        let text = format!(r#"{{"iss":"{did}","aud":"did:web:pds.test","exp":{},"iat":{now},"lxm":"{nsid}","jti":"x"}}"#, now + 60);
        let Ok(claims) = json::parse(text.as_bytes(), &cbor::Limits::RECORD) else { unreachable!() };
        let hers = token::sign_service(&key(&world, &made), &claims);
        let bearer = |token: &str| Some(format!("Bearer {token}"));
        let mut others = vec![
            ("nobody", None, "AuthenticationRequired"),
            ("a session", bearer(&made.at("accessJwt")), "BadJwtType"),
            ("its refresh token", bearer(&made.at("refreshJwt")), "BadJwtType"),
            ("an app password's session", bearer(&plain), "BadJwtType"),
            ("a privileged one's", bearer(&privileged), "BadJwtType"),
            ("an app's, by OAuth", Some(format!("DPoP {}", made.at("accessJwt"))), "AuthenticationRequired"),
            ("the account's own token for this method", bearer(&hers), "UntrustedIss"),
            ("a stranger's", bearer(&stranger.token(nsid)), "UntrustedIss"),
            ("the moderation service's for another method", bearer(&mods.token("com.atproto.server.createAccount")), "BadJwtLexiconMethod"),
            ("the operator's password as a token", bearer("admin-pass"), "BadJwt"),
            ("the account's password", Some(basic("alice.pds.test", "alice-pass")), "AuthenticationRequired"),
            ("a wrong password", Some(basic("admin", "admin-pas")), "AuthenticationRequired"),
            ("the password of somebody else", Some(basic("root", "admin-pass")), "AuthenticationRequired"),
            ("no password", Some(basic("admin", "")), "AuthenticationRequired"),
        ];
        let is_operators = is_operators(ask);
        let token = bearer(&mods.token(nsid));
        if is_operators {
            others.push(("the moderation service's", token.clone(), ""));
        }
        for (who, header, error) in &others {
            let reply = go(&world, &with(ask, header.as_deref()));
            let error = if is_operators { "AuthenticationRequired" } else { error };
            assert_eq!((reply.status, reply.at("error").as_str()), (401, error), "{nsid}, {who}: {}", reply.text());
            assert!(reply.headers.get("cache-control") == Some("private"), "{nsid}, {who}");
        }
        assert!(everything(&world, number_of(&world, &made)) == before, "{nsid}");
    }
    // Those who may. What each of them changes is what `everything` would have shown above. The last one deletes the account.
    for ask in &all {
        let mut headers = vec![basic("admin", "admin-pass")];
        if !is_operators(ask) {
            headers.push(format!("Bearer {}", mods.token(&ask.nsid)));
        }
        let before = everything(&world, number_of(&world, &made));
        for header in headers {
            go(&world, &with(ask, Some(&header))).ok();
            super::mails::rest(&world);
        }
        let is_same = world.server.store.account(&did).is_some() && everything(&world, number_of(&world, &made)) == before;
        assert_eq!(is_same, ask.nsid.contains(".get"), "{}", ask.nsid);
    }
}

// ---- What there is

fn info(world: &World, did: &str) -> Reply {
    go(world, &Ask::get(INFO, &format!("did={did}")).admin())
}

fn infos(world: &World, dids: &[&str]) -> Reply {
    let query: Vec<String> = dids.iter().map(|did| format!("dids={did}")).collect();
    go(world, &Ask::get(INFOS, &query.join("&")).admin())
}

#[test]
fn an_account_as_the_operator_sees_it() {
    for is_required in [false, true] {
        let world = World::with(|config| config.invite_required = is_required);
        invite_at(&world, "door", 2, false, "admin", 1);
        let body = r#"{"handle":"alice.pds.test","email":"Alice@example.com","password":"alice-pass","inviteCode":"door"}"#;
        let made = go(&world, &Ask::post("com.atproto.server.createAccount", body)).ok();
        let (did, number) = (made.at("did"), number_of(&world, &made));
        let at = String::from_utf8(rows(&world, 0, "u/door")[0].1.clone()).unwrap();
        change(&world, &did, |account| account.created = 1234);
        let start = format!(r#"{{"did":"{did}","handle":"alice.pds.test","email":"alice@example.com","indexedAt":"1970-01-01T00:00:01.234Z""#);
        let door = |shown: &str| {
            format!(r#""invitedBy":{{"code":"door","available":2,"disabled":{shown},"forAccount":"admin","createdBy":"admin","createdAt":"1970-01-01T00:00:00.001Z","uses":[{{"usedBy":"{did}","usedAt":"{at}"}}]}},"#)
        };
        let codes = |shown: &str, own: &str| if is_required { format!("{}\"invites\":[{own}],", door(shown)) } else { String::new() };
        assert_eq!(info(&world, &did).ok().text(), format!(r#"{start},{}"invitesDisabled":false}}"#, codes("false", "")));

        // Whatever state it is in
        change(&world, &did, |account| {
            (account.confirmed, account.deactivated, account.takedown, account.no_invites) = (Some(2000), Some(3000), Some("x".into()), true);
        });
        invite_at(&world, "door", 1, true, "admin", 1);
        invite_at(&world, "hers", 0, false, &did, 2);
        used(&world, "hers", &[("did:web:bob.zz", "2026-12-19T00:00:00.000Z")]);
        let own = format!(
            r#"{{"code":"hers","available":1,"disabled":false,"forAccount":"{did}","createdBy":"admin","createdAt":"1970-01-01T00:00:00.002Z","uses":[{{"usedBy":"did:web:bob.zz","usedAt":"2026-12-19T00:00:00.000Z"}}]}}"#
        );
        let whole = format!(
            r#"{start},"emailConfirmedAt":"1970-01-01T00:00:02.000Z",{}"invitesDisabled":true,"deactivatedAt":"1970-01-01T00:00:03.000Z"}}"#,
            codes("true", &own),
        );
        assert_eq!(info(&world, &did).ok().text(), whole);

        let bob = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
        info(&world, bob).is(400, "NotFound", "Account not found");
        assert_eq!(infos(&world, &[bob]).ok().text(), r#"{"infos":[]}"#);
        super::steps::settle_in(&world, bob);
        let bobs = info(&world, bob).ok().text();
        assert!(!bobs.contains("email") && !bobs.contains("invitedBy"), "{bobs}");
        // Each once
        assert_eq!(infos(&world, &[bob, "did:web:nobody.zz", &did, bob]).ok().text(), format!(r#"{{"infos":[{bobs},{whole}]}}"#));
        assert!(rows(&world, number, "a/").len() == 1);
    }
}

#[test]
fn many_who_came_with_the_same_code() {
    let world = World::with(|config| config.invite_required = true);
    let dids: Vec<String> = (0..100_001).map(|number| format!("did:web:{number}.zz")).collect();
    invite_at(&world, "door", 0, false, "admin", 1);
    used(&world, "door", &dids.iter().map(|did| (did.as_str(), "2026-12-19T00:00:00.000Z")).collect::<Vec<_>>());
    for did in &dids[..2] {
        super::steps::settle_in(&world, did);
        change(&world, did, |account| account.invite = Some("door".into()));
    }
    let walked = walk(&world, &Ask::get(INFOS, &format!("dids={}", dids[0])).admin(), |_, _| Act::Go);
    assert_eq!(walked.names(), ["cold"]);
    assert_eq!(walked.reply.ok().text().matches("usedBy").count(), 100_001);
    let message = "Too many uses of invite codes for one answer. Ask for fewer accounts at once";
    infos(&world, &[&dids[0], &dids[1]]).is(400, "InvalidRequest", message);
}
