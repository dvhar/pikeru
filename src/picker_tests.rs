use super::*;

#[test]
fn clicks_are_matched_by_path() {
    let mut timer = ClickTimer::default();
    timer.preclick("/dir/a".into());
    assert!(matches!(timer.click("/dir/a".into(), false), ClickType::Single));

    timer.preclick("/dir/b".into());
    assert!(matches!(timer.click("/dir/b".into(), false), ClickType::Single));

    timer.preclick("/dir/b".into());
    timer.forget("/dir/a");
    assert!(matches!(timer.click("/dir/b".into(), false), ClickType::Double));

    timer.preclick("/dir/b".into());
    timer.forget("/dir/b");
    assert!(matches!(timer.click("/dir/b".into(), false), ClickType::Pass));
    timer.preclick("/dir/b".into());
    assert!(matches!(timer.click("/dir/b".into(), false), ClickType::Single));
}

#[test]
fn loading_thumbnail_keeps_the_item_and_blocks_duplicate_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let mut item = FItem::new(dir.path().into(), 7);
    let mut job = item.begin_thumbnail(10).unwrap();
    assert!(item.isdir());
    assert_eq!(job.nav_id, 7);
    assert_eq!(job.path, item.path);
    assert!(item.begin_thumbnail(11).is_none());

    item.sel = true;
    item.items_idx = 1;
    item.display_idx = 2;
    job.thumb_handle = Some(Handle::from_pixels(1, 1, vec![0; 4]));
    item.finish_thumbnail(job);
    assert!(!item.thumb_loading);
    assert!(item.thumb_handle.is_some());
    assert!(item.sel);
    assert_eq!((item.items_idx, item.display_idx), (1, 2));
}

#[tokio::test]
async fn search_includes_visible_files_added_to_an_empty_directory() {
    let (sender, commands) = unbounded_channel();
    let (results, mut receiver) = unbounded_channel();
    let worker = tokio::spawn(search_loop(commands, results));

    sender.send(SearchEvent::NewItems(vec![], 7)).unwrap();
    sender.send(SearchEvent::NewView(vec![])).unwrap();
    sender.send(SearchEvent::Search("report".into(), 1, true)).unwrap();
    assert!(matches!(receiver.recv().await, Some(SearchEvent::Results(found, 7, 0, _, 1)) if found.is_empty()));

    sender.send(SearchEvent::AddItems(vec!["/dir/report.txt".into(), "/dir/.report.txt".into()])).unwrap();
    sender.send(SearchEvent::AddView(vec![0])).unwrap();
    sender.send(SearchEvent::Search("report".into(), 2, true)).unwrap();
    assert!(matches!(receiver.recv().await, Some(SearchEvent::Results(found, 7, 2, _, 2)) if found.len() == 1 && found[0].0 == 0));

    drop(sender);
    worker.await.unwrap();
}

#[tokio::test]
async fn substring_search_uses_smart_case_when_fuzzy_search_is_disabled() {
    let (sender, commands) = unbounded_channel();
    let (results, mut receiver) = unbounded_channel();
    let worker = tokio::spawn(search_loop(commands, results));

    sender.send(SearchEvent::NewItems(vec![
        "/dir/Report.TXT".into(),
        "/dir/report.txt".into(),
        "/dir/r-e-p-o-r-t.txt".into(),
    ], 7)).unwrap();
    sender.send(SearchEvent::NewView(vec![0, 1, 2])).unwrap();
    sender.send(SearchEvent::Search("report".into(), 1, false)).unwrap();

    assert!(matches!(receiver.recv().await, Some(SearchEvent::Results(found, 7, 3, _, 1)) if found.len() == 2 && found.iter().all(|(i, _)| *i < 2)));

    sender.send(SearchEvent::Search("Report".into(), 2, false)).unwrap();
    assert!(matches!(receiver.recv().await, Some(SearchEvent::Results(found, 7, 3, _, 2)) if found.len() == 1 && found[0].0 == 0));

    drop(sender);
    worker.await.unwrap();
}
