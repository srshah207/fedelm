//! WHAT: Unit and property tests for IDM byte-chunk planning and Content-Range parsing.
//! WHY:  Guarantees zero gaps/overlaps in parallel downloads and strict RFC 9110 parsing.
//! FLOW: Sizes/headers -> `plan_byte_chunks` / `parse_content_range` / `downsample_chunk_states`.

use app_domain::chunk_planner::{
    downsample_chunk_states, parse_content_range, plan_byte_chunks, ChunkVisualState,
    ParallelDownloadConfig, ParsedContentRange,
};
use proptest::prelude::*;
use rstest::rstest;

proptest! {
    #[test]
    fn planned_chunks_cover_exact_byte_range_without_gaps_or_overlaps(
        total_bytes in 2u64..10_000_000,
        start_ratio in 0u64..50,
        conns in 1u8..=16,
    ) {
        let start_offset = (total_bytes * start_ratio / 100).min(total_bytes - 1);
        let cfg = ParallelDownloadConfig {
            max_connections: conns,
            min_parallel_bytes: 1,
            min_chunk_bytes: 64 * 1024,
            max_chunk_bytes: 8 * 1024 * 1024,
            max_chunk_retries: 4,
        };

        let chunks = plan_byte_chunks(start_offset, total_bytes, &cfg);
        prop_assert!(!chunks.is_empty());
        prop_assert_eq!(chunks[0].start, start_offset);
        prop_assert_eq!(chunks[chunks.len() - 1].end, total_bytes - 1);

        let mut expected_start = start_offset;
        let mut total_covered = 0u64;
        for (idx, chunk) in chunks.iter().enumerate() {
            prop_assert_eq!(usize::try_from(chunk.index).unwrap(), idx);
            prop_assert_eq!(chunk.start, expected_start);
            prop_assert!(chunk.end >= chunk.start);
            total_covered += chunk.len();
            expected_start = chunk.end + 1;
        }
        prop_assert_eq!(total_covered, total_bytes - start_offset);
    }
}

#[rstest]
#[case("bytes 0-4095/10485760", ParsedContentRange::Bytes { first_byte: 0, last_byte: 4095, complete_length: 10_485_760 })]
#[case("bytes 0-4095/*", ParsedContentRange::BytesUnknownLength { first_byte: 0, last_byte: 4095 })]
#[case("bytes */10485760", ParsedContentRange::Unsatisfied { complete_length: 10_485_760 })]
fn parse_content_range_accepts_rfc9110_forms(
    #[case] header: &str,
    #[case] expected: ParsedContentRange,
) {
    assert_eq!(parse_content_range(header).unwrap(), expected);
}

#[rstest]
#[case("")]
#[case("items 0-5/10")]
#[case("bytes 10-5/100")]
#[case("garbage")]
fn parse_content_range_rejects_invalid_headers(#[case] header: &str) {
    assert!(parse_content_range(header).is_err());
}

#[test]
fn downsample_chunk_states_preserves_slot_budget_and_priority() {
    let states = vec![
        ChunkVisualState::Done,
        ChunkVisualState::Done,
        ChunkVisualState::Active,
        ChunkVisualState::Pending,
        ChunkVisualState::Retrying,
        ChunkVisualState::Done,
    ];
    let bar = downsample_chunk_states(&states, 3);
    assert_eq!(bar.len(), 3);
    assert_eq!(bar[0], ChunkVisualState::Done);
    assert_eq!(bar[1], ChunkVisualState::Active);
    assert_eq!(bar[2], ChunkVisualState::Retrying);
}
