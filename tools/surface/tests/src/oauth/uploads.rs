//! What an app has put up and no record names (crates/server/src/staged.rt): each app has room of its own, and what it has goes when its access ends, however that ends.

use super::list::{end_from, seen_from};
use super::methods::go;
use super::pages::{account, session, sign_in};
use super::pushes::form;
use super::tokens::{exchange, grants, login_with, new_verifier, refresh_as, revoke_as};
use crate::accounts::mails::{mailed, request_reset, reset};
use crate::accounts::sessions::{self, is_revoked};
use crate::accounts::status::{DOWN, UP, order};
use crate::accounts::steps::put;
use crate::blobs::{UPLOAD, cid_of, staged, waiting, write};
use crate::sync::Owner;
use crate::waiting::{HOUR, files, is_full};
use crate::world::{Ask, Reply, World, now_ms};
use server::Grant;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

const SCOPE: &str = "atproto blob:*/* rpc:com.atproto.repo.uploadBlob?aud=*";
/// As large as a blob can be here
const LARGE: usize = 100_000;

/// Alice, by her own password.
fn begin() -> (World, Owner) {
    let world = World::with(|config| config.has_oauth = true);
    let did = account(&world, "alice");
    let number = world.server.store.account(&did).unwrap();
    let token = session(&world, &sign_in("alice.pds.test", "alice-pass", "")).ok().at("accessJwt");
    (world, Owner { did, number, token })
}

/// An app that Alice has let in, with a token that a service got from it for uploads here.
struct App {
    client: String,
    access: String,
    refresh: String,
    service: String,
}

impl App {
    fn new(world: &World) -> App {
        let client = format!("http://localhost?{}", form(&[("scope", SCOPE)]));
        let answer = exchange(world, &login_with(world, &client, "alice", SCOPE, &new_verifier())).ok();
        let (access, refresh) = (answer.at("access_token"), answer.at("refresh_token"));
        let query = format!("aud=did:web:pds.test&lxm={UPLOAD}&exp={}", now_ms() / 1000 + 3000);
        let service = go(world, &Ask::get("com.atproto.server.getServiceAuth", &query), &access).ok().at("token");
        App { client, access, refresh, service }
    }

    fn uploads(&self, world: &World, bytes: &[u8]) -> Reply {
        go(world, &Ask::upload(UPLOAD, "text/plain", bytes), &self.access)
    }

    /// The service does it.
    fn has_uploaded(&self, world: &World, bytes: &[u8]) -> Reply {
        world.ask(&Ask::upload(UPLOAD, "text/plain", bytes).bearer(&self.service))
    }
}

#[test]
fn each_app_has_room_of_its_own() {
    let (world, alice) = begin();
    let (first, second) = (App::new(&world), App::new(&world));
    let large = |byte: u8| vec![byte; LARGE];
    // Whether it does so itself or by a service.
    for byte in 0..20 {
        let reply = if byte % 2 == 0 { first.uploads(&world, &large(byte)) } else { first.has_uploaded(&world, &large(byte)) };
        reply.ok();
    }
    is_full(first.uploads(&world, b"!"));
    is_full(first.has_uploaded(&world, b"!"));
    // It takes nothing from the account's owner, and a refresh gives it no more.
    (0..20).for_each(|byte| drop(alice.upload(&world, "text/plain", &large(100 + byte)).ok()));
    let next = refresh_as(&world, &first.client, &first.refresh).ok();
    is_full(go(&world, &Ask::upload(UPLOAD, "text/plain", b"!"), &next.at("access_token")));
    assert_eq!(staged(&world, &alice), (40, 4_000_000, 40));
    // All of an account have twice as much together, until one is put out.
    is_full(second.uploads(&world, b"!"));
    revoke_as(&world, &first.client, &next.at("refresh_token")).ok();
    assert_eq!((staged(&world, &alice), files(&world, &alice)), ((20, 2_000_000, 20), 20));
    (0..20).for_each(|byte| drop(second.uploads(&world, &large(200 + byte)).ok()));
    // The same as soon as its two weeks are over, before anybody has removed anything.
    let third = App::new(&world);
    is_full(third.uploads(&world, b"!"));
    let (id, grant) = grants(&world).into_iter().max_by_key(|one| waiting(&world, &alice).iter().any(|by| by.0.ends_with(&one.0))).unwrap();
    put(&world, alice.number, vec![(id.into_bytes(), Some(Grant { created: now_ms() - 14 * 24 * HOUR, ..grant }.write()))]);
    third.uploads(&world, b"!").ok();
    assert_eq!(staged(&world, &alice).0, 41);
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum End {
    /// The app gives back its access.
    SignOut,
    /// The account's owner does it, on the page that lists all of them.
    OnThePage,
    /// Somebody comes with a refresh token that was used.
    Replay,
    /// The two weeks are over, and nobody does anything.
    Over,
    /// The account lets in more apps than it can have, and this one was used the longest time ago.
    Crowded,
    NewPassword,
    Takedown,
}

/// Whatever ends an app's access, what it has put up goes, by its own token or by one that it gave to a service, and neither token is good for anything more. What a record names
/// stays, and so does what others of the account have put up.
#[test]
fn whatever_ends_an_app_takes_its_uploads_along() {
    for end in [End::SignOut, End::OnThePage, End::Replay, End::Over, End::Crowded, End::NewPassword, End::Takedown] {
        let (world, alice) = begin();
        let first = App::new(&world);
        let id = grants(&world).remove(0).0;
        let second = App::new(&world);
        first.uploads(&world, b"named").ok();
        write(&world, &alice, "a", &[(cid_of(b"named"), 5)]).ok();
        first.uploads(&world, b"by the app").ok();
        first.has_uploaded(&world, b"by its service").ok();
        second.uploads(&world, b"by another app").ok();
        alice.upload(&world, "text/plain", b"by Alice").ok();
        assert_eq!((staged(&world, &alice).0, files(&world, &alice)), (4, 5));
        let edit = |edit: &dyn Fn(&mut Grant)| {
            let mut grant = grants(&world).into_iter().find(|one| one.0 == id).unwrap().1;
            edit(&mut grant);
            put(&world, alice.number, vec![(id.clone().into_bytes(), Some(grant.write()))]);
        };
        match end {
            End::SignOut => drop(revoke_as(&world, &first.client, &first.refresh).ok()),
            End::OnThePage => {
                // The one used last is the first there.
                edit(&|grant| grant.refreshed += HOUR);
                let page = end_from(&world, "192.0.2.9", &seen_from(&world, "192.0.2.9", "alice.pds.test", "alice-pass", "")).unwrap();
                assert_eq!(page.status, 200, "{}", page.text());
            }
            End::Replay => {
                refresh_as(&world, &first.client, &first.refresh).ok();
                refresh_as(&world, &first.client, &first.refresh).is_refused(400, "invalid_grant", "Refresh token replayed");
            }
            End::Over => {
                edit(&|grant| grant.created = now_ms() - 14 * 24 * HOUR);
                // It counts for nobody from that moment on, and the sweeper removes it.
                assert_eq!(staged(&world, &alice).0, 4);
                server::clear_staged(&world.server, &|_| {});
            }
            End::Crowded => {
                edit(&|grant| grant.refreshed = 1);
                let other = grants(&world).into_iter().find(|one| one.0 != id).unwrap().1;
                let many = (0..198u64).map(|number| (format!("o/g/{number:016x}").into_bytes(), Some(Grant { refreshed: number + 2, ..other.clone() }.write()))).collect();
                put(&world, alice.number, many);
                App::new(&world);
            }
            End::NewPassword => {
                world.ask(&request_reset("alice@example.com")).ok();
                sessions::go(&world, &reset(&mailed(&world, "password reset"), "a-new-pass")).ok();
            }
            End::Takedown => drop(world.ask(&order(&alice.did, DOWN)).ok()),
        }
        // A new password and a takedown end all of them, and the owner's sessions.
        let is_all = [End::NewPassword, End::Takedown].contains(&end);
        assert_eq!((staged(&world, &alice).0, files(&world, &alice)), if is_all { (0, 1) } else { (2, 3) }, "{end:?}");
        assert_eq!(waiting(&world, &alice).iter().filter(|one| one.0.ends_with(&id)).count(), 0);
        if end == End::Takedown {
            first.has_uploaded(&world, b"more").is(401, "AccountTakedown", "Account has been taken down");
            world.ask(&order(&alice.did, UP)).ok();
        }
        is_revoked(&first.has_uploaded(&world, b"more"));
        assert_eq!(first.uploads(&world, b"more").status, 401);
        assert_eq!(second.uploads(&world, b"more").status, if is_all { 401 } else { 200 }, "{end:?}");
    }
}

/// The two weeks are for apps without a key of their own. What one that signs has put up stays as long as its access does.
#[test]
fn an_app_that_signs_keeps_its_uploads() {
    let (world, alice) = begin();
    let app = App::new(&world);
    let (id, grant) = grants(&world).remove(0);
    app.uploads(&world, b"by the app").ok();
    for (unused, left) in [(90, 1), (92, 0)] {
        let refreshed = now_ms() - unused * 24 * HOUR;
        let row = Grant { signer: Some("its key".to_string()), created: refreshed - 24 * HOUR, refreshed, ..grant.clone() }.write();
        put(&world, alice.number, vec![(id.clone().into_bytes(), Some(row))]);
        server::clear_staged(&world.server, &|_| {});
        assert_eq!((staged(&world, &alice).0, files(&world, &alice)), (left, left as usize), "{unused} days");
    }
}

/// Nothing in the store changes when the time of an app is over. So an upload that began a moment before is still written, after everybody has looked for what has to go. It counts
/// for nobody, and goes the next time.
#[test]
fn an_upload_as_the_time_runs_out() {
    let (world, alice) = begin();
    let app = App::new(&world);
    let (id, grant) = grants(&world).remove(0);
    let ends = now_ms() + 2000;
    let row = Grant { created: ends - 14 * 24 * HOUR, ..grant }.write();
    put(&world, alice.number, vec![(id.into_bytes(), Some(row))]);
    let server = world.server.clone();
    let has_looked = Arc::new(AtomicBool::new(false));
    let looked = has_looked.clone();
    world.server.store.standin_meanwhile(Box::new(move || {
        std::thread::sleep(Duration::from_millis((ends + 1).saturating_sub(now_ms())));
        server::clear_staged(&server, &|_| {});
        looked.store(true, Ordering::Relaxed);
    }));
    app.uploads(&world, b"late").ok();
    assert!(has_looked.load(Ordering::Relaxed));
    assert_eq!((staged(&world, &alice).0, files(&world, &alice)), (1, 1));
    assert_eq!(app.uploads(&world, b"later").status, 401);
    server::clear_staged(&world.server, &|_| {});
    assert_eq!((staged(&world, &alice), files(&world, &alice)), ((0, 0, 0), 0));
}

/// The same, but whoever clears up has found another one of the app's already when this one comes. It stays in the count, or nobody would look for it again.
#[test]
fn an_upload_while_the_others_go() {
    let (world, alice) = begin();
    let app = App::new(&world);
    app.uploads(&world, b"early").ok();
    let (id, grant) = grants(&world).remove(0);
    let ends = now_ms() + 2000;
    let row = Grant { created: ends - 14 * 24 * HOUR, ..grant }.write();
    put(&world, alice.number, vec![(id.into_bytes(), Some(row))]);
    let (has_found, found) = mpsc::channel::<()>();
    let (is_there, there) = mpsc::channel::<()>();
    let (server, clearer) = (world.server.clone(), Arc::new(Mutex::new(None)));
    let started = clearer.clone();
    // The upload has been let in and isn't written.
    world.server.store.standin_meanwhile(Box::new(move || {
        std::thread::sleep(Duration::from_millis((ends + 1).saturating_sub(now_ms())));
        // The first one is found and still there.
        server.store.standin_meanwhile(Box::new(move || {
            has_found.send(()).unwrap();
            there.recv().unwrap();
        }));
        *started.lock().unwrap() = Some(std::thread::spawn(move || server::clear_staged(&server, &|_| {})));
        found.recv_timeout(Duration::from_secs(10)).expect("nobody clears up");
    }));
    app.uploads(&world, b"late").ok();
    is_there.send(()).unwrap();
    clearer.lock().unwrap().take().unwrap().join().unwrap();
    assert_eq!((staged(&world, &alice).0, files(&world, &alice)), (1, 1));
    server::clear_staged(&world.server, &|_| {});
    assert_eq!((staged(&world, &alice), files(&world, &alice)), ((0, 0, 0), 0));
}
