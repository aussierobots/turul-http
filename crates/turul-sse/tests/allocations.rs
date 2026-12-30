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
        // The profiler counts every thread, the test runner's included, so another thread's block can land inside
        // one measurement. The encoder's own count is the same each time: the lowest of several is it.
        let mut length = 0;
        let blocks = (0..16)
            .map(|_| {
                let before = dhat::HeapStats::get().total_blocks;
                length = event.encode(64 * 1024).expect("within the limit").len();
                dhat::HeapStats::get().total_blocks - before
            })
            .min()
            .expect("measured");
        assert_eq!(blocks, 1, "{length} bytes encoded in {blocks} blocks");
    }
}
