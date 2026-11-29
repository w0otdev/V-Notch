//! Criterion microbenchmarks for M05 Power, Privacy, Notifications, AI Usage, Weather & Countdown.
#![forbid(unsafe_code)]
#![allow(
    missing_docs,
    reason = "criterion_group! macro generates an undocumented pub fn benches()"
)]

use std::hint::black_box;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use vnotch_core::ai_usage::{
    build_claude_bridge_command_utf8, inspect_codex_rpc_line, parse_codex_usage_bytes,
};
use vnotch_core::notify::{
    BgraImageView, NotificationEvalInput, NotificationEvalScratch, SeenNotificationRing,
    compute_icon_crop_bounds,
};
use vnotch_core::power::{
    CountdownEngine, RawBtBatteryCandidate, TICKS_PER_SECOND, clean_city, dedup_merge_bt_indices,
    detect_bluetooth_device_type, parse_forecast_json,
};
use vnotch_core::privacy::{ActiveAppItem, ObsLogTailer, merge_active_apps};

fn bench_bt_pnp_dedup_merge_256(c: &mut Criterion) {
    let present_ids: Vec<String> = (0..128)
        .map(|i| format!(r"BTHENUM\Dev_{i:04}\8&1a2b&0&Addr{i:04}"))
        .collect();
    let candidates: Vec<RawBtBatteryCandidate> = (0..256)
        .map(|i| RawBtBatteryCandidate {
            instance_id: format!(r"BTHENUM\Dev_{:04}\8&1a2b&0&Addr{:04}", i % 192, i % 192),
            resolved_id: format!("bluetooth:00000000-0000-0000-0000-{:012x}", i % 128),
            name: format!("Device {i}"),
            percentage: i % 101,
            devnode_healthy: i % 2 == 0,
        })
        .collect();

    let mut group = c.benchmark_group("m05_power_bt");
    group.throughput(Throughput::Elements(256));
    group.bench_function("bt_pnp_dedup_merge_256", |b| {
        b.iter(|| {
            black_box(dedup_merge_bt_indices(
                black_box(&present_ids),
                black_box(&candidates),
            ))
        });
    });
    group.finish();
}

fn bench_bt_detect_device_type_1k(c: &mut Criterion) {
    let samples = [
        "AirPods Pro 2",
        "JBL Flip 6",
        "Keychron K2 Pro",
        "MX Master 3S",
        "Xbox Wireless Controller",
        "iPhone 15 Pro",
        "Generic Accessory",
        "Sony WH-1000XM5",
    ];
    let names: Vec<String> = (0..1000)
        .map(|i| format!("{} #{i}", samples[i % samples.len()]))
        .collect();

    let mut group = c.benchmark_group("m05_power_bt_type");
    group.throughput(Throughput::Elements(1000));
    group.bench_function("bt_detect_device_type_1k", |b| {
        b.iter(|| {
            let mut sum = 0i32;
            for name in &names {
                sum += detect_bluetooth_device_type(black_box(name)) as i32;
            }
            black_box(sum)
        });
    });
    group.finish();
}

fn bench_privacy_merge_active_apps_500(c: &mut Criterion) {
    let names: Vec<String> = (0..500)
        .map(|i| format!("ConsumerApp_{:03}", i % 200))
        .collect();
    let items: Vec<ActiveAppItem<'_>> = names
        .iter()
        .zip(0i64..)
        .map(|(n, ts)| ActiveAppItem {
            name: n.as_str(),
            last_start_file_time: ts,
        })
        .collect();

    let mut group = c.benchmark_group("m05_privacy");
    group.throughput(Throughput::Elements(500));
    group.bench_function("privacy_merge_active_apps_500", |b| {
        b.iter(|| black_box(merge_active_apps(black_box(&items), true)));
    });
    group.finish();
}

fn bench_privacy_obs_log_tail_1mib(c: &mut Criterion) {
    let mut payload = Vec::with_capacity(1024 * 1024 + 256);
    let noise_line = b"12:34:56.789: [obs] video encode frame ok bitrate=6000kbps fps=60.00\n";
    while payload.len() < 1024 * 1024 - 128 {
        payload.extend_from_slice(noise_line);
    }
    payload.extend_from_slice(b"12:35:00.000: ==== Recording Start ===\n");
    payload.extend_from_slice(b"12:35:01.000: ==== Recording Stop ===\n");

    let mut group = c.benchmark_group("m05_privacy_obs");
    group.throughput(Throughput::Bytes(payload.len() as u64));
    group.bench_function("privacy_obs_log_tail_1mib", |b| {
        b.iter(|| {
            let mut tailer = ObsLogTailer::default();
            black_box(tailer.feed(black_box(&payload)))
        });
    });
    group.finish();
}

fn bench_appnotify_eval_dedup_1k(c: &mut Criterion) {
    let titles: Vec<String> = (0..1000)
        .map(|i| format!("Notification Title {i}"))
        .collect();
    let bodies: Vec<String> = (0..1000)
        .map(|i| format!("Body message   number {i}\r\nSecond line"))
        .collect();

    let mut group = c.benchmark_group("m05_notify");
    group.throughput(Throughput::Elements(1000));
    group.bench_function("appnotify_eval_dedup_1k", |b| {
        b.iter(|| {
            let mut ring = SeenNotificationRing::new();
            let mut scratch = NotificationEvalScratch::default();
            let now = 1_700_000_000_000i64;
            let mut accepted = 0u32;
            for (idx, (title, body)) in titles.iter().zip(bodies.iter()).enumerate() {
                let id_u32 = u32::try_from(idx + 1).unwrap_or(u32::MAX);
                let offset_ms = i64::try_from(idx).unwrap_or(0);
                let res = ring.evaluate_and_format_into(
                    NotificationEvalInput {
                        notification_id: id_u32,
                        creation_unix_ms: now,
                        now_unix_ms: now + offset_ms,
                        app_id: "com.squirrel.Discord.Discord",
                        app_name: "Discord",
                        title,
                        body,
                    },
                    &mut scratch,
                );
                accepted += u32::from(res.is_some());
            }
            black_box(accepted)
        });
    });
    group.finish();
}

fn bench_appnotify_icon_crop_64x64(c: &mut Criterion) {
    let w = 64usize;
    let h = 64usize;
    let mut bgra = vec![0u8; w * h * 4];
    for y in 8..56 {
        for x in 8..56 {
            let idx = (y * w + x) * 4;
            bgra[idx..idx + 4].copy_from_slice(&[200, 210, 220, 255]);
        }
    }

    let mut group = c.benchmark_group("m05_notify_crop");
    group.throughput(Throughput::Bytes(bgra.len() as u64));
    group.bench_function("appnotify_icon_crop_64x64", |b| {
        b.iter(|| {
            black_box(compute_icon_crop_bounds(
                BgraImageView {
                    data: black_box(&bgra),
                    width: 64,
                    height: 64,
                    stride: 64 * 4,
                },
                8,
            ))
        });
    });
    group.finish();
}

fn bench_codex_rpc_parse_128_lines(c: &mut Criterion) {
    let mut lines = Vec::with_capacity(128);
    for i in 0..127 {
        lines.push(format!(
            r#"{{"method":"codex/heartbeat","params":{{"seq":{i}}}}}"#
        ));
    }
    let final_result = r#"{"rateLimitsByLimitId":{"codex":{"primary":{"usedPercent":44.5,"windowDurationMins":300,"resetsAt":1800010000},"secondary":{"usedPercent":12.0,"windowDurationMins":10080,"resetsAt":1800500000}},"spark":{"primary":{"usedPercent":10,"windowDurationMins":60,"resetsAt":1800003600}}}}"#;
    lines.push(format!(r#"{{"id":3,"result":{final_result}}}"#));

    let mut group = c.benchmark_group("m05_ai_usage");
    group.throughput(Throughput::Elements(128));
    group.bench_function("codex_rpc_parse_128_lines", |b| {
        b.iter(|| {
            let mut parsed = 0usize;
            for line in &lines {
                let _ = black_box(inspect_codex_rpc_line(black_box(line), 3));
            }
            let usage = parse_codex_usage_bytes(
                black_box(final_result.as_bytes()),
                1_800_000_000,
                Some("pro"),
                Some("dev@example.test"),
            );
            parsed += usage.windows.len();
            black_box(parsed)
        });
    });
    group.finish();
}

fn bench_claude_bridge_build_cmd(c: &mut Criterion) {
    let script = r"C:\Users\Test\AppData\Local\V-Notch\ai-usage\claude-statusline.ps1";
    let mut group = c.benchmark_group("m05_claude_bridge");
    group.throughput(Throughput::Bytes(script.len() as u64));
    group.bench_function("claude_bridge_build_cmd", |b| {
        b.iter(|| black_box(build_claude_bridge_command_utf8(black_box(script))));
    });
    group.finish();
}

fn bench_weather_forecast_parse_clean(c: &mut Criterion) {
    let payload = br#"{"current":{"temperature_2m":29.6,"weather_code":1,"is_day":1},"daily":{"temperature_2m_max":[33.4],"temperature_2m_min":[24.5]}}"#;
    let raw_city = "  Ho\u{0007} Chi Minh City  ";
    let mut group = c.benchmark_group("m05_weather");
    group.throughput(Throughput::Bytes(payload.len() as u64));
    group.bench_function("weather_forecast_parse_clean", |b| {
        b.iter(|| {
            let city = clean_city(black_box(raw_city)).unwrap_or_default();
            black_box(parse_forecast_json(black_box(payload), &city))
        });
    });
    group.finish();
}

fn bench_countdown_tick_10k(c: &mut Criterion) {
    let mut group = c.benchmark_group("m05_countdown");
    group.throughput(Throughput::Elements(10_000));
    group.bench_function("countdown_tick_10k", |b| {
        b.iter(|| {
            let mut engine = CountdownEngine::new();
            engine.set_custom_duration(1_200 * TICKS_PER_SECOND, 0);
            engine.start(0);
            let mut last_rem = 0i64;
            for step in 1..=10_000i64 {
                let snap = engine.advance_pod(step * (TICKS_PER_SECOND / 10));
                last_rem = snap.remaining_ticks;
            }
            black_box(last_rem)
        });
    });
    group.finish();
}

criterion_group!(
    benches,
    bench_bt_pnp_dedup_merge_256,
    bench_bt_detect_device_type_1k,
    bench_privacy_merge_active_apps_500,
    bench_privacy_obs_log_tail_1mib,
    bench_appnotify_eval_dedup_1k,
    bench_appnotify_icon_crop_64x64,
    bench_codex_rpc_parse_128_lines,
    bench_claude_bridge_build_cmd,
    bench_weather_forecast_parse_clean,
    bench_countdown_tick_10k,
);
criterion_main!(benches);
