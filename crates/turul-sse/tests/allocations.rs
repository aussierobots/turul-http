//! Heap blocks an event costs to encode. This file holds one test because the allocation profiler is process-wide.
#![cfg(not(target_arch = "wasm32"))]

use turul_sse::Event;

#[global_allocator]
static ALLOCATOR: dhat::Alloc = dhat::Alloc;

#[test]
fn an_event_is_encoded_in_one_allocation() {
    let events = [
        Event {
            data: "x".repeat(200),
            ..Event::default()
        },
        Event {
            id: Some("task-0001:17".to_owned()),
            event: Some("progress".to_owned()),
            data: "first\nsecond\r\nthird\rfourth\n".repeat(8),
            retry: Some(1_500),
        },
        Event::default(),
    ];
    let _profiler = dhat::Profiler::builder().testing().build();
    for event in &events {
        let before = dhat::HeapStats::get().total_blocks;
        let encoded = event.encode(64 * 1024).expect("within the limit");
        let blocks = dhat::HeapStats::get().total_blocks - before;
        assert_eq!(
            blocks,
            1,
            "{} bytes encoded in {blocks} blocks",
            encoded.len()
        );
    }
}
