//! Spec 011, AC2: versions of the road in a real Postgres.
#![allow(clippy::unwrap_used)]

use caudalis_db::{DbError, NotNow, Standing, finish, revert, stage};
use caudalis_integration::DatabaseServer;
use caudalis_proto::SiteId;

fn have(standing: &Standing) -> [Option<u64>; 2] {
    ["a", "b"].map(|site| standing.get(&SiteId::new(site)).map(|a| a.version))
}

#[tokio::test(flavor = "multi_thread")]
async fn versions_and_who_runs_them() {
    let server = tokio::task::spawn_blocking(DatabaseServer::new)
        .await
        .unwrap();
    let (admin, node) = (server.admin(), server.node());
    let mut session = admin.connect().await.unwrap();
    // Two people do it at the same time.
    let mut other = admin.connect().await.unwrap();
    let (one, two) = tokio::join!(session.migrate(), other.migrate());
    let (one, two) = (one.unwrap(), two.unwrap());
    assert!(one + two > 0 && one.min(two) == 0, "{one} {two}");
    assert_eq!(session.migrate().await.unwrap(), 0);

    // Numbers without a gap, whoever is first.
    let adding = (0..8).map(|n| {
        let admin = admin.clone();
        tokio::spawn(async move {
            let mut session = admin.connect().await.unwrap();
            let text = format!("road {n}");
            let number = session.add("kim", "a note", &text).await.unwrap();
            assert_eq!(session.road(number).await.unwrap(), text);
            number
        })
    });
    let mut numbers = Vec::new();
    for added in adding.collect::<Vec<_>>() {
        numbers.push(added.await.unwrap());
    }
    numbers.sort_unstable();
    assert_eq!(numbers, (1..=8).collect::<Vec<_>>());
    let versions = session.versions().await.unwrap();
    // With the one that stands for the file of the installation.
    assert_eq!((versions.len(), versions[0].number), (9, 8));
    assert_eq!(
        (&*versions[0].author, &*versions[0].note),
        ("kim", "a note")
    );
    assert!(matches!(session.road(9).await, Err(DbError::NoVersion(9))));

    // Site a is in control.
    let (a, b) = (SiteId::new("a"), SiteId::new("b"));
    let staged = |version| session_change(move |s, a, b| stage(s, b, a, version));
    let standing = session.assign("kim", staged(1)).await.unwrap();
    assert_eq!(have(&standing), [None, Some(1)]);
    let same = session.assign("kim", staged(0)).await;
    assert!(matches!(same, Err(DbError::NotNow(NotNow::There(..)))));
    let serial = standing[&b].serial;
    let standing = session.assign("kim", |s| finish(s, &b, serial, &a)).await;
    assert_eq!(have(&standing.unwrap()), [Some(1), Some(1)]);
    // Nothing of a step that fails is kept.
    let missing = session.assign("kim", staged(9)).await;
    assert!(matches!(missing, Err(DbError::Postgres(_))), "{missing:?}");
    // Two people go back at the same time. The second finds what the first has done.
    session.assign("kim", staged(2)).await.unwrap();
    session.assign("kim", staged(3)).await.unwrap();
    let one = session.assign("kim", revert);
    let two = other.assign("sam", revert);
    let (one, two) = tokio::join!(one, two);
    assert_ne!(one.is_ok(), two.is_ok(), "{one:?} {two:?}");
    session.assign("kim", staged(2)).await.unwrap();

    // A node reads that, and can change nothing.
    let mut reader = node.connect().await.unwrap();
    let standing = reader.standing().await.unwrap();
    assert!(matches!(have(&standing), [Some(1), Some(2)]));
    assert_eq!(reader.road(1).await.unwrap().len(), 6);
    let denied = [
        reader.add("x", "x", "x").await.map(|_| ()),
        reader.assign("x", revert).await.map(|_| ()),
        reader.migrate().await.map(|_| ()),
    ];
    for denied in denied {
        let error = denied.unwrap_err().to_string();
        assert!(error.contains("permission denied"), "{error}");
    }
    let standing = session.assign("kim", revert).await.unwrap();
    assert_eq!(have(&standing), [Some(1), Some(1)]);

    // Not even the owner changes what was.
    for change in [
        "UPDATE config_version SET road = 'x'",
        "DELETE FROM assignment",
        "TRUNCATE assignment",
    ] {
        let error = server.sql(change).unwrap_err();
        assert!(error.contains("never changed"), "{error}");
    }

    // Nobody is somebody else, and nobody comes without a certificate.
    for (user, certificate) in [("caudalis_admin", "node-a1"), ("caudalis_node", "admin")] {
        assert!(server.as_user(user, certificate).connect().await.is_err());
    }
    assert!(server.with("caudalis_node", None).connect().await.is_err());

    // A server that accepts and then says nothing does not hide the other for long (A3).
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = silent.local_addr().unwrap().port();
    let both = server.beside("caudalis_node", "node-a1", port);
    for attempt in 0.. {
        // Half of all attempts begin with the silent one.
        assert!(attempt < 12, "never the other");
        if both.connect().await.is_ok() {
            break;
        }
    }

    // A connection that is gone is an error, and a new one works.
    server.docker.kill("db");
    assert!(reader.standing().await.is_err());
    server.docker.start("db");
    for _ in 0..100 {
        // It may have another address.
        if let Ok(reader) = server.node().connect().await {
            assert_eq!(have(&reader.standing().await.unwrap()), [Some(1), Some(1)]);
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("the database does not come back");
}

type Change = Vec<(SiteId, u64, Option<u64>)>;

fn session_change(
    change: impl FnOnce(&Standing, &SiteId, &SiteId) -> Result<Change, NotNow>,
) -> impl FnOnce(&Standing) -> Result<Change, NotNow> {
    move |standing| change(standing, &"a".into(), &"b".into())
}
