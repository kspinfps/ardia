use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ardia_state::sync_engine::IndexMap;
use ardia_state::sync_engine::scope::ApplyRecords;
use ardia_state::tabs::same_page_key;
use ardia_state::{BrowserState, ProfileId};
use serde_json::Value;

use super::{PIN_GROUP, PIN_TAB};

pub fn pair_up<L, R>(
    locals: &[L],
    remotes: &[R],
    same: impl Fn(&L, &R) -> bool,
) -> Vec<(usize, usize)> {
    let mut taken = vec![false; locals.len()];
    let mut pairs = Vec::new();
    for (r, remote) in remotes.iter().enumerate() {
        if let Some(l) = (0..locals.len()).find(|&l| !taken[l] && same(&locals[l], remote)) {
            taken[l] = true;
            pairs.push((l, r));
        }
    }
    pairs
}

struct LocalPin {
    key: String,
    home: String,
    url: String,
    group: Option<String>,
}

struct RemotePin<'a> {
    key: &'a str,
    url: &'a str,
    group: Option<&'a str>,
}

fn text<'a>(v: &'a Value, field: &str) -> Option<&'a str> {
    v.get(field).and_then(Value::as_str)
}

pub fn claim_unsynced(
    s: &mut BrowserState,
    profile: &ProfileId,
    visible: &IndexMap<String, Value>,
    records: &ApplyRecords,
) {
    if records.joined {
        return;
    }
    let unsynced = |prefix: &str, key: &str| -> bool {
        let k = format!("{prefix}{key}");
        !records.known(&k) && records.base(&k).is_none()
    };
    let groups = claim_groups(s, profile, visible, &unsynced);
    rename_groups(s, profile, &groups);
    let pins = claim_pins(s, profile, visible, &unsynced);
    rename_tabs(s, profile, &pins);
}

fn claim_groups(
    s: &BrowserState,
    profile: &ProfileId,
    visible: &IndexMap<String, Value>,
    unsynced: &dyn Fn(&str, &str) -> bool,
) -> HashMap<String, String> {
    let mine = || s.groups.values().filter(|g| g.profile_id == *profile);
    let held: HashSet<&str> = mine().map(|g| g.pin_key()).collect();
    let remotes: Vec<(&str, &str)> = visible
        .iter()
        .filter_map(|(k, v)| {
            let key = k.strip_prefix(PIN_GROUP)?;
            (!held.contains(key)).then(|| (key, text(v, "n").unwrap_or_default()))
        })
        .collect();
    let mut locals: Vec<(String, String)> = mine()
        .filter(|g| g.pinned && unsynced(PIN_GROUP, g.pin_key()))
        .map(|g| (g.pin_key().to_owned(), g.name.clone()))
        .collect();
    locals.sort();
    locals.dedup_by(|a, b| a.0 == b.0);
    pair_up(&locals, &remotes, |(_, name), (_, remote)| name == remote)
        .into_iter()
        .map(|(l, r)| (locals[l].0.clone(), remotes[r].0.to_owned()))
        .collect()
}

fn claim_pins(
    s: &BrowserState,
    profile: &ProfileId,
    visible: &IndexMap<String, Value>,
    unsynced: &dyn Fn(&str, &str) -> bool,
) -> HashMap<String, String> {
    let member_of: HashMap<&str, &str> = s
        .groups
        .values()
        .filter(|g| g.pinned && g.profile_id == *profile)
        .flat_map(|g| g.tab_ids.iter().map(move |t| (t.as_str(), g.pin_key())))
        .collect();
    let mine = || s.tabs.values().filter(|t| t.profile_id == *profile);
    let held: HashSet<&str> = mine().map(|t| t.pin_key()).collect();
    let remotes: Vec<RemotePin> = visible
        .iter()
        .filter_map(|(k, v)| {
            let key = k.strip_prefix(PIN_TAB)?;
            let url = text(v, "u").filter(|u| !u.is_empty())?;
            (!held.contains(key)).then(|| RemotePin {
                key,
                url,
                group: text(v, "g"),
            })
        })
        .collect();
    let mut locals: Vec<LocalPin> = mine()
        .filter(|t| t.pin.is_some() || member_of.contains_key(t.id.as_str()))
        .filter(|t| unsynced(PIN_TAB, t.pin_key()))
        .map(|t| LocalPin {
            key: t.pin_key().to_owned(),
            home: t.pin_home().to_owned(),
            url: t.url.clone(),
            group: member_of.get(t.id.as_str()).map(|g| (*g).to_owned()),
        })
        .collect();
    locals.sort_by(|a, b| a.key.cmp(&b.key));
    locals.dedup_by(|a, b| a.key == b.key);
    let same = |local: &LocalPin, remote: &RemotePin| {
        local.group.as_deref() == remote.group
            && [&local.home, &local.url]
                .into_iter()
                .any(|u| !u.is_empty() && same_page_key(u, remote.url))
    };
    pair_up(&locals, &remotes, same)
        .into_iter()
        .map(|(l, r)| (locals[l].key.clone(), remotes[r].key.to_owned()))
        .collect()
}

fn rename_groups(s: &mut BrowserState, profile: &ProfileId, renames: &HashMap<String, String>) {
    if renames.is_empty() {
        return;
    }
    for g in Arc::make_mut(&mut s.groups).values_mut() {
        if g.profile_id != *profile {
            continue;
        }
        let Some(to) = renames.get(g.pin_key()) else {
            continue;
        };
        let g = Arc::make_mut(g);
        g.pin_key = (*to != g.id.as_str()).then(|| to.clone());
    }
}

fn rename_tabs(s: &mut BrowserState, profile: &ProfileId, renames: &HashMap<String, String>) {
    if renames.is_empty() {
        return;
    }
    for t in Arc::make_mut(&mut s.tabs).values_mut() {
        if t.profile_id != *profile {
            continue;
        }
        let Some(to) = renames.get(t.pin_key()) else {
            continue;
        };
        let t = Arc::make_mut(t);
        t.pin_key = (*to != t.id.as_str()).then(|| to.clone());
    }
}

#[cfg(kani)]
mod proofs {
    use super::pair_up;

    #[kani::proof]
    #[kani::unwind(5)]
    fn pairing_claims_each_side_at_most_once_and_leaves_no_match_unclaimed() {
        let locals: [u8; 3] = kani::any();
        let remotes: [u8; 3] = kani::any();
        let pairs = pair_up(&locals, &remotes, |l, r| l == r);
        let mut local_used = [false; 3];
        let mut remote_used = [false; 3];
        for &(l, r) in &pairs {
            assert!(locals[l] == remotes[r]);
            assert!(!local_used[l] && !remote_used[r]);
            local_used[l] = true;
            remote_used[r] = true;
        }
        for l in 0..3 {
            for r in 0..3 {
                assert!(local_used[l] || remote_used[r] || locals[l] != remotes[r]);
            }
        }
    }
}
