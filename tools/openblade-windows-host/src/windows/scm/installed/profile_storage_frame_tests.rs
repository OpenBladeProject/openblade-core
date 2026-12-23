//! The status frame limit of a profile save: managed's decisions replayed
//! from `profile-frame-limit-vectors.json`, and the exact limit of this
//! service's own encoder.
use super::*;
use crate::service_status::profile_frame::LIMIT_BYTES;
use openblade_domain::profile_set::ApplicationProfile;

const VECTORS: &str = include_str!("../../../../tests/data/profile-frame-limit-vectors.json");

/// The recorded application profile, bound as the request reader binds it.
fn template(model: &Model) -> ApplicationProfile {
    let vectors = json::parse(VECTORS.as_bytes()).unwrap();
    let mut set = profile_set::encode::profile_set(&requested(model));
    let json::Json::Object(members) = &mut set else {
        unreachable!()
    };
    for (member, value) in members.iter_mut() {
        if member == "applicationProfiles" {
            *value = json::Json::Array(vec![vectors.member("application").unwrap().clone()]);
        }
    }
    let frame = json::write(&json::Json::Object(vec![("profiles".into(), set)]), false);
    let bound = crate::service_status::ProfilesBody::bind(&frame).unwrap();
    bound.profiles().unwrap().application_profiles[0].clone()
}

/// The saved set with `count` application profiles that differ as managed's
/// do, in id, name and path.
fn sized(count: usize) -> ProfileSet {
    let model = Model::committed();
    let template = template(&model);
    let mut set = requested(&model);
    set.application_profiles = (0..count)
        .map(|index| {
            let mut application = template.clone();
            application.id = format!("{:08x}-0000-0000-0000-000000000000", index + 1);
            application.name = format!("Game {index:03}");
            application.executable_path = format!(r"C:\Games\game-{index:03}.exe");
            application
        })
        .collect();
    set
}

/// A store whose saved set is `profiles`, written without the check.
fn holding(profiles: &ProfileSet) -> (Model, Arc<Storage>) {
    let model = Model::committed();
    let storage = model.storage();
    let (_, validator) = validator();
    let saved = committed(&model, &validator).unwrap().unwrap();
    storage
        .commit(
            &mut storage.state.lock().unwrap(),
            &saved,
            profiles,
            None,
            &validator,
            "unreadable",
        )
        .unwrap();
    (model, storage)
}

fn refusal() -> ProfileSave {
    ProfileSave::Rejected(TOO_LARGE.into())
}

fn bytes(set: &ProfileSet) -> usize {
    published().largest_frame_bytes(set).unwrap()
}

/// `set` padded through its application names until its frame is exactly
/// `target` bytes; a name character in ASCII is one byte.
fn padded(mut set: ProfileSet, target: usize) -> ProfileSet {
    let mut missing = target - bytes(&set);
    for application in &mut set.application_profiles {
        let room = ApplicationProfile::MAXIMUM_NAME_LENGTH - application.name.len();
        let add = room.min(missing);
        application.name.push_str(&"x".repeat(add));
        missing -= add;
    }
    assert_eq!(bytes(&set), target);
    set
}

/// The most application profiles whose frame fits.
fn fitting_count() -> usize {
    (0..)
        .take_while(|&count| bytes(&sized(count)) <= LIMIT_BYTES)
        .last()
        .unwrap()
}

#[test]
fn managed_decisions_around_the_limit_are_replayed() {
    let vectors = json::parse(VECTORS.as_bytes()).unwrap();
    let rows = match vectors.member("rows").unwrap() {
        json::Json::Array(rows) => rows,
        _ => panic!("rows"),
    };
    let count =
        |row: &json::Json, name: &str| row.member(name).unwrap().integer(0, 128).unwrap() as usize;
    for row in rows {
        let name = row.member("name").and_then(json::Json::text).unwrap();
        let saved = sized(count(row, "saved"));
        let (model, storage) = holding(&saved);
        let prior = model.snapshot();
        let outcome = storage
            .save_profiles(&sized(count(row, "requested")), &published())
            .unwrap();
        let managed = match row.member("status").unwrap().integer(0, 3).unwrap() {
            0 => ProfileSave::Stored,
            _ => ProfileSave::Rejected(
                row.member("message")
                    .and_then(json::Json::text)
                    .unwrap()
                    .into(),
            ),
        };
        assert_eq!(outcome, managed, "{name}");
        if outcome != ProfileSave::Stored {
            assert_eq!(outcome, refusal(), "{name}");
            assert_eq!(model.snapshot(), prior, "{name}: nothing was written");
        }
    }
    assert_eq!(rows.len(), 7);
    // The two Services write different statuses; their limits stay closer
    // than the rows stand to managed's.
    let limit = count(&vectors, "limit");
    let margin = count(&vectors, "margin");
    assert!(
        fitting_count().abs_diff(limit) < margin,
        "{} {limit}",
        fitting_count()
    );
}

#[test]
fn a_growing_set_is_stored_to_the_exact_limit_and_no_further() {
    let count = fitting_count();
    let base = sized(count);
    for (target, expected) in [
        (LIMIT_BYTES, ProfileSave::Stored),
        (LIMIT_BYTES + 1, refusal()),
    ] {
        let set = padded(base.clone(), target);
        let (model, storage) = holding(&sized(1));
        let prior = model.snapshot();
        assert_eq!(
            storage.save_profiles(&set, &published()).unwrap(),
            expected,
            "{target}"
        );
        assert_eq!(model.snapshot() == prior, expected != ProfileSave::Stored);
    }
}

#[test]
fn a_set_over_the_limit_is_kept_or_shrunk_but_not_grown_by_a_byte() {
    let over = padded(sized(fitting_count() + 1), LIMIT_BYTES + 1500);
    for (target, expected) in [
        (LIMIT_BYTES + 1500, ProfileSave::Stored),
        (LIMIT_BYTES + 1499, ProfileSave::Stored),
        (LIMIT_BYTES + 1501, refusal()),
    ] {
        let mut set = over.clone();
        // The last name is the one with room to spare.
        let name = &mut set.application_profiles.last_mut().unwrap().name;
        match target.cmp(&bytes(&over)) {
            std::cmp::Ordering::Less => {
                name.pop();
            }
            std::cmp::Ordering::Greater => name.push('x'),
            std::cmp::Ordering::Equal => {}
        }
        assert_eq!(bytes(&set), target);
        let (_, storage) = holding(&over);
        assert_eq!(
            storage.save_profiles(&set, &published()).unwrap(),
            expected,
            "{target}"
        );
    }
}
