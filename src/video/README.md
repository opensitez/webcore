# WebCore Video/Audio Module

This module owns HTML media element behavior. Format parsing and decoding now
live in the standalone `webmedia` crate; WebCore re-exports those modules to
preserve existing paths.

- `mod.rs`: `Document` media state, lifecycle events, time progression, seeking,
  volume/mute/rate state, and SVG eventbase bridging.
- `controls.rs`: native `<audio controls>` / `<video controls>` display-list
  painting and shared control hit geometry.
- `source.rs`: source selection and conservative `canPlayType` MIME support.
- `tracks.rs`: `<track>` discovery as text-track metadata.
- `mp4_source.rs`: bounded MP4 index discovery using local seeks or validated
  HTTP ranges. A trailing `moov` does not require buffering the preceding media;
  indexed samples then arrive over one sequential stream.
- `integration_tests.rs`: browser-side tests of decoded frames, metadata, and
  playback presentation.

In `webmedia::video`:

- `backend.rs`: codec/backend trait and neutral decoded media types.
- `av1.rs`: incremental AV1 framing and in-house picture decoding.
- `h264.rs`: bounded `avcC`, length-prefixed NAL, 2003/2005 parameter sets,
  IDR I-slice headers, and limited 2003 Baseline intra reconstruction.
- `h264_cabac.rs`: original 2003 CABAC arithmetic core, I-slice macroblock
  type, prediction, coded-block-pattern, QP, 4x4 luma and 4:2:0 chroma-DC
  residual syntax, plus the 2005 8x8 transform flag.
- `h264_transform.rs`: original 2003 frame zig-zag scan, 4x4 inverse
  scaling/integer transform, chroma QP mapping and chroma DC transform, with
  bounded coefficient checks.
- `h264_intra.rs`: all nine original 2003 luma Intra_4x4 prediction modes
  and decoding-order 16x16 luma macroblock construction, plus DC-only 4:2:0
  chroma macroblock reconstruction.
- `mp4.rs`: front-loaded MP4/AVC sample-table indexing, including decode and
  presentation timing and byte offsets.
- `mp4_avc.rs`: shared AVC packet decoding, prediction/reference storage and
  presentation reordering. Consumed fragmented sample metadata is compacted.
- `mp4_demux.rs`: shared audio/video packet demuxing, including an index-seeded
  classic MP4 path with absolute sample offsets and the incremental fragment path.
- `hls.rs`: bounded RFC 8216 master/media playlist parsing.
- `mpeg_ts.rs`: incremental TS188 PAT/PMT/PES demuxing with CRC, continuity,
  adaptation-field, length and timestamp validation.
- `transport_media.rs`: Annex B AVC and ADTS AAC adapters over the existing
  decoders; codec state survives ordinary segment boundaries.

The in-house AVC implementation is scoped to the original 2003 recommendation
and its March 2005 High-family additions. Later AVC extensions are out of scope.
This technical boundary is not a patent-clearance determination.
- `y4m.rs`: dependency-free incremental YUV4MPEG2 frame decoding for raw video streams.
- `symphonia_backend.rs`: optional `audio-symphonia` implementation for audio
  decoding into interleaved `f32` samples.

Y4M sources are fetched incrementally from local files or HTTP(S), decoded,
queued against the media clock, and painted through the existing image command.
Compressed MP4 and WebM use separate audio/video codec workers, bounded queues,
the shared PCM output clock and the common presentation/compositor path.

## HLS

`hls_source.rs` schedules media windows and fetches segments on a worker.
`playback_hls.rs` shares the existing playback controls, byte reservations, PCM
delivery and frame updates. Both `.m3u8` and HLS MIME-typed `<source>` elements
are supported without a page JavaScript player.

The playback path supports unencrypted, muxed H.264/AAC TS segments, VOD
seeking/looping, live playlist refresh, HTTP byte ranges and discontinuities.
Remote playlists cannot open local files. Slow video delivery catches up at
configuration-bearing IDR packets rather than blocking audio demux indefinitely.

Encrypted segments, separate rendition fetching, low-latency partial segments,
and HLS initialization-map/fMP4 playback are explicitly unsupported in this path.
The parser models maps, but parsing support alone is not playback support.

For local verification, repackage a supported H.264/AAC clip using the FFmpeg
binary into an HLS playlist, then set `WEBCORE_HLS_FIXTURE` to its file URL for
the ignored `bounded_hls_video_delivery` and `public_hls_pipeline` tests. Set
`WEBMEDIA_TS_FIXTURE` to the playlist directory for the codec-adapter fixture
test. FFmpeg is a fixture generator, not a runtime decoder dependency.
