# Outgoing video thumbnail coverage

`tests/video_uploads.rs` replaces every assertion and all five dynamically printed PASS
checkpoints in the former `scripts/smoke-video-upload.py`. Both scenarios drive the built application's
actual sign-in, secure-storage setup, attachment review, and confirmation using an isolated
PTY and the shared localhost Matrix fixture. Neither sends a real Matrix message or opens
an external player.

| Former checkpoint | Rust assertion |
| --- | --- |
| Native MOV attachment uploads authenticated video and real PNG, with matching `m.video` metadata; the printed upload order may be thumbnail-first or video-first. | `video_attachment_uploads_real_thumbnail_metadata_and_paints_its_exact_pixels`: native review identifies the selected filename and `video/quicktime`; outgoing type/body/sender, exact original bytes, MIME and byte size match the checked-in MOV. Exactly two distinct uploaded MXC objects are required. The thumbnail is fully decoded as PNG64×32, with matching declared width, height, byte size and MIME. Every upload and the single event are authenticated. Both completed media POSTs must precede the referencing event PUT, allowing either media order. |
| Own video renders its provided Matrix thumbnail without downloading the original. | The Kitty inspector must observe a real placement whose decoded RGBA pixels exactly equal the uploaded PNG. The original media request list remains empty after settling. |
| Positive path preserves the composer draft, restores terminal settings and removes private files. | Unsent draft is checked before attachment and after the send. `video_flow::quit` verifies clean process/terminal exit, credential masking and removal of private video temporary files. |
| Failing optional encoder keeps one authenticated original upload and one valid video-only event. | `optional_video_encoder_failure_preserves_one_clean_video_only_send` installs the shared interpreter-free failing encoder and requires its invocation marker. The one media object contains the exact MOV bytes/MIME. Exactly one authenticated `m.video` event is required, with correct filename/size and no `thumbnail_url`, `thumbnail_file` or `thumbnail_info`. |
| Fallback path preserves the draft, restores terminal settings and removes private files. | The same draft and clean-shutdown assertions run independently in the encoder-failure case. |

Both cases recheck upload/event counts after an additional observation interval, so duplicate
generation, duplicate sends and premature references cannot pass on an earlier snapshot.
The shared `video_flow` owns fixture bytes, launch options, encoder marker and private-file
checks; neither video scenario imports another scenario. `MatrixFixture::uploaded_media`
returns only bounded synthetic uploaded media, with session credentials excluded from
diagnostic snapshots.

Run against a prebuilt application with a working optional `ffmpeg` in PATH:

```sh
ODE_TEST_BINARY=/absolute/path/to/ode \
  cargo test -p ode-terminal-harness --test video_uploads -- --ignored --test-threads=1
```

These tests cover an unencrypted synthetic room through the real SDK upload queue. They
do not independently test encrypted thumbnail transport or external video players.
