# Đo nền hiệu năng — 12/12/2026

Đo trên Windows x64 sau khi sửa lỗi nền, trước khi thay đổi chỉ mục. DLL Release từ `db9d575f`, WPF từ `084b1dba` cùng bản sửa ban đầu cho khung thông báo. Hai bản DLL riêng cho ứng dụng và test có mã băm trùng với từng đầu ra Cargo tương ứng. Không dùng bản lỗi `cd402de8` để tính mức tăng tốc.

| Chỉ số | Trung vị ± độ lệch chuẩn mẫu, 5 lần |
|---|---:|
| Lần tìm đầu, gồm dựng chỉ mục (ms) | 188,34 ± 14,00 |
| 1.016 truy vấn có chỉ mục (ms) | 7,249 ± 0,238 |
| Phân tích CHANGELOG.md (ms) | 0,1223 ± 0,0136 |
| Đổi vi → en (ms) | 1,4818 ± 0,4841 |
| Loaded lần đầu trong testhost (ms) | 1102,81 ± 63,63 |
| RAM đỉnh testhost (MiB) | 232,44 ± 2,49 |
| Trễ lần mở Settings đầu tiên (ms) | 34,00 ± 4,56 |
| Trễ lần mở Notch đầu tiên (ms) | 25,10 ± 5,89 |
| FFI mỗi truy vấn, tính cả giải phóng | 2 ± 0 |
| DLL Rust Release (byte) | 19402752 ± 0 |
| Build Rust Release có cache (ms) | 553,69 ± 48,49 |

Mỗi lần tìm đầu giải phóng chỉ mục trước khi đo. Truy vấn “Accent color” trả kết quả đa ngôn ngữ. Các lô đã có chỉ mục lấy mỗi chuỗi thứ 20 trong tập 20.315 chuỗi khác nhau của 17 locale. SHA-256 của toàn bộ kết quả tìm theo thứ tự UTF-8 là `88e7568ff2f122537c8c055db599f314f080a45f9c16368378199d33b6da7308`. Bộ đo đếm lệnh tìm và giải phóng vùng nhớ ABI, đọc kích thước DLL từ hệ thống tệp. Phép đo build chạy Cargo trên mã nguồn đã biên dịch, không sửa file giữa các lần.

Mỗi mẫu WPF dùng một testhost mới với registry riêng, lấy Loaded lần đầu, RAM đỉnh của testhost và thời gian trễ vượt khoảng hẹn 10 ms khi mở lần đầu. Các con số bao gồm hạ tầng test. Mốc Loaded tính từ lúc tạo cửa sổ trong tiến trình. Chi tiết cách chạy trong [báo cáo](REPORT.md).

Độ lệch chuẩn của lần tìm đầu là khoảng 7,4% trung vị. Chỉ ghi nhận tăng tốc khi vượt cả nhiễu và 5%. Đo đối chứng lại các chỉ số có chênh lệch lớn hơn 2% nhưng còn trong nhiễu.

---

# Đo nền hiệu năng — 09/12/2026

Trạng thái lượt đầu: **dừng vì test nền thất bại**. Người dùng sau đó yêu cầu sửa nền trên cùng nhánh và tiếp tục. Các số đo đỏ ban đầu dưới đây được giữ để đối chiếu; kết quả tiếp tục nằm ở phần cuối.

## Mã nguồn và môi trường

- Thư mục: D:/CodeShii/V-Notch.
- Nhánh nguồn: development; nhánh mới: perf/overnight-audit.
- Commit đo nền: d49bf8eab6dcd0e6b1e65b88b6397c5ff5324b6d.
- Khi kiểm tra ban đầu, repo đang merge; reflog cho thấy merge được hoàn tất bởi tiến trình khác trước khi tạo nhánh. Agent không giải quyết conflict, abort merge hay sửa lịch sử. Working tree sạch ngay sau khi tạo nhánh và trước khi viết báo cáo.
- Thời gian: khoảng 17:12–17:21 ngày 09/12/2026, Asia/Bangkok (UTC+7).
- Rust: rustc 1.100.0 (0ef1bc386 2026-11-09), cargo 1.100.0 (3acc79c0c 2026-11-05).
- .NET SDK: 10.0.404, đúng global.json. Windows theo Environment.OSVersion: Microsoft Windows NT 10.0.19044.0; 16 logical processors. Chuỗi OS này không phải xác minh edition/build thực tế bằng CIM.
- Cargo dùng --offline --locked; .NET dùng --no-restore. Không thêm/nâng dependency, không tải công cụ.
- TEMP/TMP và DOTNET_CLI_HOME của các tiến trình đo được đặt trong artifacts/perf-overnight-20261209. Telemetry .NET tắt; không bật tùy chọn build translation runtime có tải nguồn.

## Kết quả và thời gian

Thời gian là wall clock của một lần chạy, gồm khởi động tiến trình và biên dịch khi có. Đây không phải median/p95 hoặc số đo trên máy độc quyền. Không xóa cache hay clean build; build Rust đầu tiên biên dịch lại nhiều crate. Pipeline tests chạy trong lúc build Rust; kiểm tra format chạy trong lúc build .NET.

| Hạng mục | Exit code | Wall time (giây) | Kết quả |
| --- | ---: | ---: | --- |
| Rust Release build | 0 | 411.7958410 | Thành công, DLL và uninstaller |
| .NET Release solution build, warnings as errors | 1 | 51.3720114 | xUnit2012, test project không biên dịch được |
| Clippy workspace/all-targets, gồm clippy::perf | 101 | 63.1687528 | Lỗi có sẵn ở vnotch-core; cả lib và lib test thất bại |
| Rust format, chỉ kiểm tra | 1 | 8.0867750 | Nhiều khác biệt format có sẵn; không tự format |
| Test pipeline Python | 0 | 4.0394335 | 23 test xanh; unittest tự báo 3.548 giây |
| Test C# Release, có biên dịch | 1 | 7.7028045 | Thất bại ở bước biên dịch; **0 test case C# được chạy** |
| Thử python3 trên PATH | 9009 | 0.1346202 | Alias Microsoft Store, không phải test failure; đã chạy lại bằng Python có sẵn |

Test C# thất bại lúc 17:21:15 UTC+7. Dừng mọi tối ưu và không khởi chạy kiểm tra/benchmark mới sau thời điểm này. Clippy đã khởi chạy trước đó, hoàn tất lúc 17:21:42; kết quả được giữ làm bằng chứng nền.

### Lỗi chặn test nền

~~~text
Tests/MainWindowAnimationHelperTests.cs(107,17): error xUnit2012:
Do not use Assert.True() to check if a value exists in a collection.
Use Assert.Contains instead.
~~~

Dòng nguồn có sẵn:

~~~csharp
Assert.True(offsets.Any(offset => offset.HasAnimatedProperties));
~~~

Không sửa test, không tắt analyzer, không hạ mức cảnh báo và không dùng assembly test cũ để báo xanh.

### Kích thước binary

Ghi nhận sau build Rust thành công, trước khi lệnh test nền thất bại:

| Artifact | Số byte | MiB |
| --- | ---: | ---: |
| rust/target/release/vnotch_rust.dll | 19,404,800 | 18.505859375 |
| rust/target/release/vnotch-uninstall.exe | 628,736 | 0.599609375 |

Đây là kích thước file logic của artifact Rust, không phải installer hay tổng footprint ứng dụng.

## Chưa đo

- Criterion: tìm thấy 15 target benchmark trong rust/crates/vnotch-bench/Cargo.toml, đã có criterion trong dev-dependencies. Không thêm harness/dependency mới; chưa chạy benchmark vì dừng tại test nền.
- Rust unit/golden tests và C# runtime tests: chưa chạy; không tuyên bố bộ test toàn repo xanh.
- Startup, RAM toàn ứng dụng, CPU/độ trễ thao tác chính: chưa đo. Lượt chạy đã dừng; ngoài ra công cụ MemoryProbe hiện khởi tạo service thật nên không phù hợp hàng rào cấm gọi dịch vụ thật nếu chưa có môi trường cô lập.
- Không có số đo sau tối ưu, allocation profile hay CPU profile. Không suy diễn cải thiện từ thời gian build hoặc cảnh báo lint.

## Bằng chứng gốc

Các file máy cục bộ nằm trong [artifacts/perf-overnight-20261209](../../artifacts/perf-overnight-20261209/), được giữ nguyên và bị gitignore theo quy ước repo:

- environment.json, baseline-commands.json.
- baseline-managed-test.json, baseline-rust-fmt-check.json.
- baseline-pipeline-test.json, baseline-pipeline-bundled-python.json.
- rust-release-build.log, managed-release-build.log, managed-baseline-test.log.
- rust-clippy-perf.log, rust-fmt-check.log.
- pipeline-tests.log, pipeline-tests-bundled-python.log.

Số liệu chính và lỗi chặn đã được lưu trực tiếp trong tài liệu này để còn đọc được khi không có artifact cục bộ. Lệnh tái chạy nằm trong [REPORT.md](REPORT.md).

## Tiếp tục theo yêu cầu sửa nền — 09/12/2026

Người dùng cho phép sửa lỗi nền trên `perf/overnight-audit`, giữ ý nghĩa test và bật nguyên analyzer. Chưa giữ bản vá tối ưu nào.

- Rust core: 491 unit test + 92 golden case xanh; FFI: 407 unit + 3 download loopback; uninstaller: 3 xanh.
- Clippy `--workspace --all-targets -- -D warnings -W clippy::perf`: xanh, 36,55 s.
- Rust Release rebuild: 368,9777913 s; DLL 19.402.240 byte, uninstaller 628.736 byte.
- C# Release build: 0 warning/error. Bộ headless đầy đủ đang kiểm chứng.
- Dữ liệu thô và TRX: `artifacts/perf-resume-20261209/`; mỗi lượt có log riêng.

## Bàn giao theo yêu cầu chốt

- Bản sửa heuristic ảnh gây 3 regression decode 320 px đã bị bỏ, cùng test Rust chỉ thêm cho thử nghiệm đó. Các test C# gốc không bị xóa; ca false positive letterbox gốc còn cần sửa.
- Clippy cuối sau rollback: 23,94 s, exit 0; format check qua. Kết quả native cuối lưu ở `wrap-native-tests.log`.
- Lượt C# chia 4 shard: 689 case (688 qua, 1 timing fail), 1.223 qua, 1.159 case (1.156 qua, 3 regression ảnh), 862 qua. Tổng 3.933 case: 3.929 qua / 4 fail / 0 skip. Nhóm Performance/ArchitectureScale 14 case chưa chạy riêng trong lượt này.
- Có 1.223 + 862 case qua ở hai shard đầy đủ, cùng 53 case sửa riêng trước đó; không cộng các lượt chồng lặp thành coverage mới.
- Build C++ bằng MSVC 14.44 có sẵn: 3.464 sentence/chunk checks qua.
- Startup fixture gồm 3 mẫu: construction 545,4607 / 120,9946 / 66,5754 ms; loaded 1.070,1739 / 455,6951 / 407,6082 ms; allocation managed 9.128.960 / 4.739.264 / 4.528.608 byte.
- Working set 231.837.696 / 144.244.736 / 158.810.112 byte; private memory 139.853.824 / 147.091.456 / 155.312.128 byte. Scope: process test host + cửa sổ WPF fixture, desktop riêng, media/audio giả, local-only; không phải cold start sản phẩm hay GPU/leak.
- Criterion harness biên dịch dở và đã dừng theo yêu cầu; chưa có latency benchmark trước/sau. Không có tối ưu được giữ hoặc tuyên bố tăng tốc.
- DLL Release/test output được build trước rollback ảnh, hiện không khớp mã Rust cuối; cần rebuild Release trước khi dùng hoặc kiểm chứng C# tiếp.

Kiểm chứng cuối sau rollback đã qua: Rust core 490 + golden 92 + FFI 407 + download loopback 3 + uninstaller 3 = 995 case. Core runtime 21,39 s, FFI 34,49 s; thời gian không gồm compile. `wrap-native-tests.log` ghi đầy đủ; exit 0. Đây là trạng thái source cuối, không phải rebuild Release. Không có test cũ bị xóa trong rollback thử nghiệm ảnh.

## Cập nhật khi yêu cầu push ngay

Build/lint xanh; Rust 998/998, Python 23/23, C++ 3.464 checks, 17 locale, 88 tình huống compatibility và 65 hồi quy input/UI xanh. Chưa chạy lại full C# sau bản sửa desktop; xem [REPORT.md](REPORT.md) để biết số đo và giới hạn chính xác.
