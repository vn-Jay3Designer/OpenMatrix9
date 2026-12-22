// SPDX-License-Identifier: LGPL-2.1-or-later
//! Undo/Redo steps stored in an .om9 file: save, close, open again, and step
//! through them as if the file had never been closed.
use om9_app::{file_lifecycle::{FileKind, FileOutcome}, session::{Controller, InvocationOrigin}};
use om9_archive::history::HistorySettings;
use om9_core::{budget::Limits, geometry::Geometry, identity::ObjectId, model::{Document, Entity}};
use std::{collections::BTreeMap, path::{Path, PathBuf}, time::{Duration, Instant}};

struct Temp(PathBuf);
impl Temp { fn new(name: &str) -> Self { Self(std::env::temp_dir().join(format!("om9-history-{name}-{}.om9", uuid::Uuid::new_v4()))) } }
impl Drop for Temp { fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); } }

type State = BTreeMap<ObjectId, Entity>;
fn state(controller: &Controller) -> State { controller.document().entities.iter().map(|(id, entity)| (*id, entity.clone())).collect() }

fn controller() -> Controller {
    let limits = Limits { max_bytes: 2 << 30, ..Limits::default() };
    Controller::new(Document::with_template_tolerance("file history"), limits).unwrap()
}
fn finish_save(controller: &mut Controller, mut outcome: FileOutcome) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while outcome != FileOutcome::Saved {
        if let Some(token) = controller.file_operation().filter(|_| !controller.file_save_worker_pending()).map(|operation| operation.token()) {
            outcome = controller.confirm_file_overwrite(token, true).unwrap();
        } else if let Some(result) = controller.poll_file_save_worker() {
            outcome = result.unwrap();
        }
        assert!(Instant::now() < deadline, "save timeout");
        std::thread::sleep(Duration::from_millis(2));
    }
}
fn save_as(controller: &mut Controller, path: &Path) {
    controller.begin_file_operation(FileKind::SaveAs).unwrap();
    let token = controller.file_operation().unwrap().token();
    let outcome = controller.accept_file_path(token, path).unwrap();
    finish_save(controller, outcome);
}
fn save(controller: &mut Controller) {
    let outcome = controller.begin_file_operation(FileKind::Save).unwrap();
    finish_save(controller, outcome);
}
fn open(path: &Path) -> Controller {
    let limits = Limits { max_bytes: 2 << 30, ..Limits::default() };
    Controller::open_archive_for_batch(path, limits).unwrap()
}
fn point(controller: &mut Controller, at: &str) { controller.submit("Point").unwrap(); controller.submit(at).unwrap(); }
/// Run every stored and in-memory step in one direction.
fn walk(controller: &mut Controller, redo: bool) -> Vec<State> {
    let mut states = vec![state(controller)];
    while controller.can_step_history(redo) {
        if redo { controller.redo().unwrap(); } else { controller.undo().unwrap(); }
        states.push(state(controller));
        assert!(states.len() < 1000);
    }
    states
}

#[test]
fn history_is_off_by_default_and_the_file_is_the_same_kind_as_before() {
    let path = Temp::new("off");
    let mut first = controller();
    point(&mut first, "1,2,3");
    save_as(&mut first, &path.0);
    assert!(om9_archive::history::read_index(&path.0).unwrap().is_none());
    let reopened = open(&path.0);
    assert_eq!(reopened.file_history_status().settings, None);
    assert!(!reopened.can_step_history(false));
}

#[test]
fn undo_and_redo_continue_after_the_file_is_opened_again() {
    let path = Temp::new("points");
    let mut first = controller();
    first.set_file_history(Some(HistorySettings::default())).unwrap();
    let mut states = vec![state(&first)];
    for i in 0..5 { point(&mut first, &format!("{i},0.1,{}", i * 2)); states.push(state(&first)); }
    let ids: Vec<_> = first.document().entities.keys().copied().take(2).collect();
    first.delete_objects(&ids).unwrap();
    states.push(state(&first));
    first.undo().unwrap(); first.undo().unwrap();
    save_as(&mut first, &path.0);
    assert!(first.take_file_history_notice().unwrap().contains("6 history steps"));

    let mut reopened = open(&path.0);
    let status = reopened.file_history_status();
    assert_eq!((status.stored_undo, status.stored_redo), (4, 2));
    assert_eq!(reopened.coordinator().undo_len(), 0, "opening must not load steps");
    assert!(!reopened.is_dirty().unwrap());
    assert_eq!(walk(&mut reopened, false), states[..=4].iter().rev().cloned().collect::<Vec<_>>());
    assert_eq!(walk(&mut reopened, true), states);

    // A new edit ends Redo, stays undoable, and the older steps stay reachable.
    let mut edited = open(&path.0);
    point(&mut edited, "9,9,9");
    assert!(!edited.can_step_history(true));
    let after_edit = state(&edited);
    save(&mut edited);
    let status = edited.file_history_status();
    assert_eq!((status.stored_undo, status.stored_redo), (5, 0));
    let mut again = open(&path.0);
    let mut expected = vec![after_edit];
    expected.extend(states[..=4].iter().rev().cloned());
    assert_eq!(walk(&mut again, false), expected);
    expected.reverse();
    assert_eq!(walk(&mut again, true), expected);

    // Steps read back from the file are copied by the next Save, in any place.
    for _ in 0..3 { again.undo().unwrap(); }
    save(&mut again);
    let mut last = open(&path.0);
    walk(&mut last, false);
    assert_eq!(walk(&mut last, true), expected);
}

#[test]
fn redo_from_the_file_is_not_offered_on_another_branch() {
    let path = Temp::new("branch");
    let mut first = controller();
    first.set_file_history(Some(HistorySettings::default())).unwrap();
    point(&mut first, "0,0,0");
    let id = *first.document().entities.keys().next().unwrap();
    first.select_objects(&[id]).unwrap();
    point(&mut first, "1,0,0");
    point(&mut first, "2,0,0");
    first.undo().unwrap();
    save_as(&mut first, &path.0);
    let mut reopened = open(&path.0);
    reopened.undo().unwrap();
    point(&mut reopened, "5,5,5");
    assert!(!reopened.can_step_history(true));
    reopened.undo().unwrap();
    reopened.redo().unwrap();
    assert!(!reopened.can_step_history(true));
    save(&mut reopened);
    assert_eq!(reopened.file_history_status().stored_redo, 0);
}

#[test]
fn switch_limits_small_save_and_delete() {
    let (path, small) = (Temp::new("switch"), Temp::new("small"));
    let mut first = controller();
    first.set_file_history(Some(HistorySettings { max_steps: 3, ..HistorySettings::default() })).unwrap();
    for i in 0..6 { point(&mut first, &format!("{i},0,0")); }
    save_as(&mut first, &path.0);
    assert_eq!(first.file_history_status().stored_undo, 3);
    assert!(first.take_file_history_notice().unwrap().contains("limit"));

    let mut reopened = open(&path.0);
    assert_eq!(reopened.file_history_status().settings.unwrap().max_steps, 3);
    assert_eq!(walk(&mut reopened, false).len(), 4);
    walk(&mut reopened, true);
    // A light copy has no history; the switch stays on for later saves.
    reopened.request_small_save();
    save_as(&mut reopened, &small.0);
    assert!(om9_archive::history::read_index(&small.0).unwrap().is_none());
    assert!(reopened.file_history_status().settings.is_some());

    let mut deleted = open(&path.0);
    deleted.delete_file_history().unwrap();
    assert!(!deleted.can_step_history(false));
    assert!(deleted.is_dirty().unwrap());
    save(&mut deleted);
    assert_eq!(deleted.file_history_status().stored_undo, 0);

    let mut off = open(&path.0);
    point(&mut off, "7,7,7");
    off.set_file_history(None).unwrap();
    save(&mut off);
    assert!(om9_archive::history::read_index(&path.0).unwrap().is_none());
    assert!(off.can_step_history(false), "switching off keeps the open session's Undo");
}

#[test]
fn a_damaged_history_still_opens_the_drawing() {
    let path = Temp::new("damage");
    let mut first = controller();
    first.set_file_history(Some(HistorySettings::default())).unwrap();
    for i in 0..3 { point(&mut first, &format!("{i},0,0")); }
    save_as(&mut first, &path.0);
    let drawing = state(&first);
    let (index, archive) = om9_archive::history::read_index(&path.0).unwrap().unwrap();
    let bytes = std::fs::read(&path.0).unwrap();

    // The index: history is dropped with a message.
    let mut damaged = bytes.clone();
    let at = damaged.len() - 80;
    damaged[at] ^= 0x55;
    std::fs::write(&path.0, &damaged).unwrap();
    let mut reopened = open(&path.0);
    assert_eq!(state(&reopened), drawing);
    assert!(!reopened.can_step_history(false));
    assert!(reopened.take_file_history_notice().unwrap().contains("could not be read"));

    // One step: Undo refuses and leaves the drawing alone.
    let mut damaged = bytes;
    damaged[(archive + index.undo[0].offset) as usize + 4] ^= 0x55;
    std::fs::write(&path.0, &damaged).unwrap();
    let mut reopened = open(&path.0);
    assert!(reopened.undo().is_err());
    assert_eq!(state(&reopened), drawing);
}

#[cfg(feature = "occt-brep")]
#[test]
fn solids_come_back_exactly_and_stay_editable() {
    if option_env!("OM9_BREP_WORKER_SHA256").is_none() { return; }
    let path = Temp::new("solids");
    let mut first = controller();
    first.set_file_history(Some(HistorySettings::default())).unwrap();
    let mut states = vec![state(&first)];
    for x in [0., 5., 20.] { first.solid_sphere_points([x, 0., 0.], 5.).unwrap(); states.push(state(&first)); }
    let ids: Vec<_> = first.document().entities.iter().map(|(id, _)| *id).collect();
    union(&mut first, &ids);
    states.push(state(&first));
    let bodies: Vec<_> = first.document().entities.keys().copied().collect();
    first.delete_objects(&bodies).unwrap();
    states.push(state(&first));
    save_as(&mut first, &path.0);
    let notice = first.take_file_history_notice().unwrap();
    assert!(notice.starts_with("Saved with 5 history steps"), "{notice}");

    let mut reopened = open(&path.0);
    assert!(reopened.document().entities.is_empty());
    assert_eq!(walk(&mut reopened, false), states.iter().rev().cloned().collect::<Vec<_>>());
    assert_eq!(walk(&mut reopened, true), states);
    // Bodies from the file are real solids: Boolean them again and save.
    for _ in 0..2 { reopened.undo().unwrap(); }
    let ids: Vec<_> = reopened.document().entities.keys().copied().collect();
    let expected = volume(&states[4]);
    union(&mut reopened, &ids);
    assert!((volume(&state(&reopened)) - expected).abs() < 1e-6);
    let mut states = states[..4].to_vec();
    states.push(state(&reopened));
    save(&mut reopened);
    let notice = reopened.take_file_history_notice().unwrap();
    assert!(notice.starts_with("Saved with 4 history steps"), "{notice}");
    let mut again = open(&path.0);
    assert_eq!(walk(&mut again, false), states.iter().rev().cloned().collect::<Vec<_>>());
    assert_eq!(walk(&mut again, true), states);
}
#[cfg(feature = "occt-brep")]
fn volume(state: &State) -> f64 {
    state.values().map(|entity| {
        let Geometry::Brep(body) = &entity.geometry else { panic!("solid expected") };
        om9_kernel::creation::measure(&body, &Limits { max_bytes: 2 << 30, ..Limits::default() }).unwrap().volume_mm3
    }).sum()
}
#[cfg(feature = "occt-brep")]
fn union(controller: &mut Controller, ids: &[ObjectId]) {
    controller.select_objects(ids).unwrap();
    controller.dispatch("OM9-SOLID-003", InvocationOrigin::Menu).unwrap();
    controller.submit("DeleteInput=Yes").unwrap();
    controller.submit("").unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while controller.boolean_union_worker_pending() {
        if let Some(result) = controller.poll_boolean_union_worker() { result.unwrap(); }
        assert!(Instant::now() < deadline, "Boolean timeout");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(controller.document().entities.len(), 1);
}
