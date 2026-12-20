use std::collections::{BTreeMap, BTreeSet};

use ardia_state::actions::{Action, NewTab};
use ardia_state::model::TabPin;
use ardia_state::{BrowserState, ProfileId};

use super::tests::{Mac, mac, open_win, pstr, tmp};

const TILES: [&str; 2] = ["https://mail.example/", "https://chat.example/channels/@me"];
const GROUP: &str = "Work";
const MEMBER: &str = "https://docs.example/";

fn profile() -> ProfileId {
    ProfileId::new("default")
}

fn set_up(m: &Mac, tiles: &[&str], group: bool) {
    let shown = m
        .store
        .snapshot()
        .main_window_for(Some(&profile()))
        .cloned();
    let win = shown.unwrap_or_else(|| open_win(&m.store, &profile(), None));
    let open = |url: &str| {
        let tab = NewTab {
            url: Some(url.into()),
            ..NewTab::default()
        };
        let act = Action::NewTab {
            window: win.clone(),
            tab,
        };
        m.store.dispatch(act).unwrap().tab.unwrap()
    };
    for url in tiles {
        let tab = open(url);
        let pin = Some(TabPin::TILE);
        m.store.dispatch(Action::SetPin { tab, pin }).unwrap();
    }
    if group {
        let tabs = vec![open(MEMBER)];
        let name = GROUP.to_owned();
        let act = Action::GroupTabs {
            tabs,
            name,
            pinned: true,
        };
        m.store.dispatch(act).unwrap();
    }
}

#[derive(Debug, PartialEq)]
struct Area {
    pins: BTreeMap<String, BTreeSet<String>>,
    groups: BTreeMap<String, BTreeSet<String>>,
}

fn area(s: &BrowserState) -> Area {
    let mine = |p: &ProfileId| *p == profile();
    let pinned_groups = || {
        s.groups
            .values()
            .filter(|g| g.pinned && mine(&g.profile_id))
    };
    let members: BTreeSet<&str> = pinned_groups()
        .flat_map(|g| g.tab_ids.iter().map(|t| t.as_str()))
        .collect();
    let mut pins: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for t in s.tabs.values().filter(|t| mine(&t.profile_id)) {
        if t.pin.is_some() || members.contains(t.id.as_str()) {
            let keys = pins.entry(t.pin_home().to_owned()).or_default();
            keys.insert(t.pin_key().to_owned());
        }
    }
    let mut groups: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for g in pinned_groups() {
        let keys = groups.entry(g.name.clone()).or_default();
        keys.insert(g.pin_key().to_owned());
    }
    Area { pins, groups }
}

fn join(a_tiles: &[&str], a_group: bool, b_tiles: &[&str], b_group: bool, a_first: bool) {
    let (folder, a, b) = (tmp(), mac("pc-a"), mac("pc-b"));
    set_up(&a, a_tiles, a_group);
    set_up(&b, b_tiles, b_group);
    let path = pstr(folder.path());
    a.engine.turn_on(&path).unwrap();
    a.cycles(2);
    b.engine.enter_phrase(&path, &a.words()).unwrap();
    for i in 0..10 {
        let (first, second) = if a_first == (i % 2 == 0) {
            (&a, &b)
        } else {
            (&b, &a)
        };
        first.cycles(1);
        second.cycles(1);
    }
    let case = format!("A {a_tiles:?} group {a_group}, B {b_tiles:?} group {b_group}");
    let (on_a, on_b) = (area(&a.store.snapshot()), area(&b.store.snapshot()));
    assert_eq!(on_a, on_b, "{case}: the two computers disagree");
    let expected: BTreeSet<&str> = a_tiles.iter().chain(b_tiles).copied().collect();
    for url in &expected {
        let keys = on_a.pins.get(*url).map_or(0, BTreeSet::len);
        assert_eq!(keys, 1, "{case}: {url} is pinned {keys} times: {on_a:?}");
    }
    let grouped = usize::from(a_group || b_group);
    let groups = on_a.groups.get(GROUP).map_or(0, BTreeSet::len);
    assert_eq!(groups, grouped, "{case}: {GROUP} is there {groups} times");
    let members = on_a.pins.get(MEMBER).map_or(0, BTreeSet::len);
    assert_eq!(members, grouped, "{case}: its tab is there {members} times");
    assert_eq!(
        on_a.pins.len(),
        expected.len() + grouped,
        "{case}: {on_a:?}"
    );
}

#[test]
fn two_computers_with_the_same_pins_and_group_end_with_one_of_each() {
    join(&TILES, true, &TILES, true, false);
}

#[test]
fn every_overlap_of_pins_and_groups_joins_without_duplicates_or_losses() {
    let subsets: [&[&str]; 4] = [&[], &TILES[..1], &TILES[1..], &TILES];
    for a_tiles in subsets {
        for b_tiles in subsets {
            for (a_group, b_group) in [(false, false), (true, false), (false, true), (true, true)] {
                for a_first in [false, true] {
                    join(a_tiles, a_group, b_tiles, b_group, a_first);
                }
            }
        }
    }
}

fn open_tabs(s: &BrowserState) -> BTreeMap<String, usize> {
    let mut urls: BTreeMap<String, usize> = BTreeMap::new();
    for t in s.tabs.values() {
        if t.profile_id == profile() && t.pin.is_none() && t.url.starts_with("https://open.") {
            *urls.entry(t.url.clone()).or_default() += 1;
        }
    }
    urls
}

#[test]
fn a_computer_joining_one_that_syncs_open_tabs_keeps_one_of_each_tab_both_had() {
    use ardia_state::actions::ProfilePatch;
    let (folder, a, b) = (tmp(), mac("pc-a"), mac("pc-b"));
    let shared = ["https://open.example/a", "https://open.example/b"];
    for m in [&a, &b] {
        let win = open_win(&m.store, &profile(), Some(shared[0]));
        let tab = NewTab {
            url: Some(shared[1].into()),
            ..NewTab::default()
        };
        m.store
            .dispatch(Action::NewTab { window: win, tab })
            .unwrap();
    }
    let path = pstr(folder.path());
    a.engine.turn_on(&path).unwrap();
    a.cycles(1);
    let patch = ProfilePatch {
        sync_tabs: Some(true),
        ..ProfilePatch::default()
    };
    let act = Action::UpdateProfile {
        profile: profile(),
        patch,
    };
    a.store.dispatch(act).unwrap();
    assert!(a.engine.set_open_tabs_synced(&profile(), true));
    a.cycles(2);
    b.engine.enter_phrase(&path, &a.words()).unwrap();
    for _ in 0..10 {
        b.cycles(1);
        a.cycles(1);
    }
    let synced = b.store.snapshot().profiles[&profile()].sync_tabs;
    assert!(synced, "the joining computer took the open tabs switch");
    let expected: BTreeMap<String, usize> = shared.iter().map(|u| ((*u).to_owned(), 1)).collect();
    assert_eq!(open_tabs(&b.store.snapshot()), expected);
    assert_eq!(open_tabs(&a.store.snapshot()), expected);
}

#[test]
fn every_profile_adapter_keyed_by_this_computers_ids_waits_until_the_scope_joins() {
    use super::adapters::pinned::open_tabs::OPEN_TABS;
    use super::adapters::pinned::{
        GROUP_LOOK, PIN_HOME, PIN_LETTERS, PIN_ORDER, PIN_ROW, TILE_FOLDER,
    };
    use super::adapters::{self, BOOKMARK, DEVICE_TABS, HISTORY, SEND, extensions::EXTENSION};
    use ardia_state::actions::ProfilePatch;
    let local_ids = [
        "pin",
        TILE_FOLDER,
        PIN_ROW,
        PIN_ORDER,
        GROUP_LOOK,
        PIN_HOME,
        PIN_LETTERS,
        OPEN_TABS,
    ];
    let shared_ids = [
        BOOKMARK,
        HISTORY,
        ardia_sync_protocol::logins::PASSWORD_PREFIX,
        EXTENSION,
        DEVICE_TABS,
        SEND,
    ];
    let (folder, a) = (tmp(), mac("pc-a"));
    a.engine.turn_on(&pstr(folder.path())).unwrap();
    a.cycles(1);
    let patch = ProfilePatch {
        sync_tabs: Some(true),
        ..ProfilePatch::default()
    };
    let act = Action::UpdateProfile {
        profile: profile(),
        patch,
    };
    a.store.dispatch(act).unwrap();
    assert!(a.engine.set_open_tabs_synced(&profile(), true));
    let inner = a.engine.inner.lock();
    let device = inner.doc.lock().device_id.clone().unwrap();
    let cx = a.engine.context(&inner, &device, None);
    let list = adapters::profile_adapters(&cx, &profile(), false, true);
    let mut seen = BTreeSet::new();
    for adapter in &list {
        let prefix = adapter.prefix();
        seen.insert(prefix.to_owned());
        if local_ids.contains(&prefix) {
            assert!(
                adapter.adopt_remote_on_join(),
                "{prefix} records are keyed by this computer's tab and group ids, so it must wait \
                 for the scope to join and claim matching remote records instead of publishing \
                 duplicates"
            );
        } else {
            assert!(
                shared_ids.contains(&prefix),
                "{prefix} is a new profile adapter: list it with the adapters keyed by ids every \
                 computer shares, or with the ones keyed by this computer's ids (which must wait \
                 until the scope joins)"
            );
        }
    }
    assert!(local_ids.iter().all(|p| seen.contains(*p)), "{seen:?}");
}
