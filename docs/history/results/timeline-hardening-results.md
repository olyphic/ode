---
kind: results
status: historical
---

# Wave 2 timeline hardening results

Completed locally on 2026-11-21. Production revision: `70bc99f`.
Both debug and release executables report that revision. The comparison uses
the previous [worker-hardening baseline](../performance/backend-hardening-baseline.md).
[Raw measurements](../baselines/2026-11-21-timeline-hardening.json) include workload,
profile, host, binary hashes, samples, and the source revision.

## Implementation

The SDK room event cache is the authoritative remote timeline source. Each room
starts with an atomic snapshot/subscription pair and applies ordered SDK diffs.
Lag recovery replaces the subscription and snapshot together. Raw sync handlers
retain verification, typing, presence, metadata, and receipt effects; they no
longer independently insert remote messages. The generic fingerprint/reinsert
scan and direct pagination insertion path are removed.

Remote message keys use SDK positions; timestamps remain display data and retain
their separate edit/poll precedence semantics. Hidden events have ordered receipt
anchors. Edits and reactions inherit their target's thread before persisted
receipts are hydrated, including targets appearing later in a snapshot.
Canonical redactions retain known thread and hidden-relation classifications.
Imported keys update the existing encrypted event and its thread routing.

Pending sends survive cache clearing and projection replacement. A successful
send acknowledgement retains its local card until the matching server event is
projected, including when the echo omits its transaction ID. Prepared replacements
merge genuine concurrent receipt changes without restoring stale gap anchors.

Ordinary append batches hydrate only their new events. Other changes prepare a
replacement outside the application lock before installation. A scoped cache
subscription pins pagination until admitted requests settle; otherwise dropping
the last view subscriber could trigger SDK auto-shrink and an extra request during
shutdown. The SDK pagination-status observer is the sole owner of the displayed
end-of-history flag, preventing old page results from closing a newer gap.

The [contract](../../architecture/timeline-contract.md) records the ownership and evidence boundaries.

## Validation

Final local checks passed on ARM64 macOS:

- 695 workspace unit/helper tests, including 15 new timeline model/SDK regressions,
  five SDK verifier regressions, and one incremental fixture regression relative
  to the previous 674-test baseline.
- All 36 applicable terminal scenarios in one final full run against the rebuilt
  debug executable, including clock skew, edits/redactions, reconnect gaps with
  overlapping history, and pending-send reconciliation.
- The disposable real Tuwunel SDK scenario and three standalone encrypted-store
  opening guards. SDK patch behavior and store guard source were unchanged by
  the final application-only receipt/history follow-up.
- Strict workspace Clippy, pinned formatting, headless compilation, and clean
  whitespace checks.
- Both vendored SDK trees reproduced exactly from checksum-pinned published
  0.19.1 archives. The previously missing SQLite patch is now recorded. CI has a
  separate patch reproduction job; no SDK upgrade was included.
- Three scale fixtures and the new ingestion fixture in each build profile, plus
  the live process fixture against both debug and release executables.

The old executable failed the new clock-skew scenario by rendering timestamp
order. Review and integrated tests also caught and corrected an auto-shrink
shutdown race, stale receipt installation, redacted edits becoming visible
messages, lost thread routing after redaction, competing EOF writers, and hidden
thread receipt hydration. The pagination test originally used PageUp alone;
it now invokes the application's explicit **Load earlier messages** action and
observes actual history delivery.

Logs and artifacts are under `target/wave2-*`. The final workspace log is
`wave2-workspace-final.log`; the final terminal run is `wave2-terminal-verified`.
Tuwunel diagnostics are under
`target/test-artifacts/ode-tuwunel-6749-68331d7f820e8c4b`.
Hosted CI and native Windows/Linux execution were not run for this wave.

## Performance

Collection ran serially after all compilation and regression scenarios finished.
The host and fixture definitions match the previous record. Release uses
optimization level 2, thin LTO, and one codegen unit. These are small-sample
descriptors from one host, not stable tail-latency estimates.

| Snapshot fixture | Debug median | Release median | Release change from prior baseline |
| --- | --- | --- | --- |
| Small | 0.452 ms | 0.067 ms | +4.7% |
| Medium | 7.566 ms | 1.372 ms | +7.7% |
| Large | 50.840 ms | 11.340 ms | +3.9% |

All snapshot medians remain within the Wave 2 20% budget. This does not claim a
significant improvement or regression from these small differences. The
controlled large writer-wait p95 is 16.86 ms versus 16.43 ms previously; it remains
a model-writer contention fixture, rather than actual SDK message latency.

The new ingestion fixture uses one SDK in-memory room, zero readers, five samples
per case, and ten-event append batches. It includes decoding, receipt hydration,
model preparation/append, lock acquisition, and installation. Network, rendering,
SQLite, and media costs are excluded.

| Loaded history | Release full rebuild median | Release ten-event append median |
| --- | --- | --- |
| 100 | 0.357 ms | 0.037 ms |
| 5,000 | 17.265 ms | 0.034 ms |
| 20,000 | 70.192 ms | 0.035 ms |

Append cost stayed approximately constant across these cases. Full replacements
still scale with loaded history, including disposal/merge work during install;
incremental replacement and lock-cost work remain in Wave 3. Debug full rebuild
at 20,000 events is about 801 ms, so release is the appropriate interactive build.

Reproduce ingestion measurements on a quiet host with:

```sh
cargo test --release --locked --bin ode \
  worker::timeline_projection_tests::ordered_cache_ingestion_baseline -- \
  --ignored --exact --nocapture --test-threads=1
```

The existing baseline record contains the scale and live fixture commands.

The live fixture again visited all ten rooms thirty times, served 800 historical
events, requested all ten authenticated PNG sources, warmed twelve unchanged sync
responses, and sampled twelve-second idle windows before and after activity.
Both profiles recovered after eight actual 503 responses without a new password
login or a send.

| Live measurement | Debug | Release |
| --- | --- | --- |
| Scripted first sign-in | 4,762 ms | 2,049 ms |
| Restore including passphrase automation/KDF | 2,188 ms | 966 ms |
| Reconnect including controlled 600 ms response delay | 860 ms | 832 ms |
| Idle CPU before/after activity, percent of one core | 4.30% / 5.44% | 0.99% / 1.23% |
| Settled RSS before/after activity | 97.12 / 318.52 MiB | 62.94 / 290.67 MiB |

Startup, restore, and reconnect remain within the 20% budget in both profiles.
Release retained RSS grew by about 228 MiB, similar to the previous 224 MiB.
RSS alone does not establish a leak or identify its owner. Allocation profiling,
explicit retention limits, and idle projection reduction remain Wave 3 work.

## Remaining scope

Historical canonical redacted messages without either raw relation metadata or a
retained classification cannot reliably reveal their original edit/thread role.
This includes data first received after redaction. The contract documents that
limit; no relationship is invented. Durable classification evidence can be
considered alongside Wave 3 retention policy.

Wave 3 also owns repeated snapshot/member/reader projection, inactive room and SDK
subscription retention, and measurement of real large-account lock behavior.
Send-queue broadcast lag can lose acknowledgement evidence before remote cache
delivery; the preexisting transient-card ambiguity merits a separate fault test.
