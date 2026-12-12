# Báo cáo hiệu năng — 12/12/2026

- Bắt đầu lúc 17:04:30 UTC+7 trên `perf/overnight-loop` từ `development` tại `cd402de8`.
- Lượt đầu dừng vì lỗi nền. Sau yêu cầu tiếp tục, đã sửa lỗi Rust và WPF rồi đo lại.
- Chạy 1/12 vòng, hoàn tác 1 vòng vì vượt 15 phút. Lúc 19:01:33 còn dưới 15 phút.
- Bản thử giảm thời gian dựng chỉ mục và tìm lần đầu từ 188,34 xuống 34,52 ms. Bản bàn giao dùng mã chỉ mục ban đầu.
- Đã xác minh kết quả truy vấn trên 20.315 chuỗi. Phần kiểm chứng và theo dõi CI tiếp tục sau hạn tối ưu 19:04:30.

## Đối chiếu trên Windows x64

Số liệu là trung vị ± độ lệch chuẩn mẫu của năm lần đo. Cột cuối dùng bản đã hoàn tác. Xem [mốc đo](baseline.md) và [nhật ký](LOOP.md).

| Chỉ số | Trước vòng 1 | Sau hoàn tác |
|---|---:|---:|
| Lần tìm đầu, gồm dựng chỉ mục (ms) | 188,34 ± 14,00 | 154,90 ± 3,24 |
| 1.016 truy vấn có chỉ mục (ms) | 7,249 ± 0,238 | 5,811 ± 0,179 |
| Phân tích CHANGELOG.md (ms) | 0,1223 ± 0,0136 | 0,1148 ± 0,0099 |
| Đổi vi → en (ms) | 1,4818 ± 0,4841 | 0,6778 ± 0,0980 |
| Loaded lần đầu trong testhost (ms) | 1102,81 ± 63,63 | 1154,66 ± 286,29 |
| RAM đỉnh testhost (MiB) | 232,44 ± 2,49 | 237,91 ± 2,89 |
| Trễ lần mở Settings đầu tiên (ms) | 34,00 ± 4,56 | 42,90 ± 10,43 |
| Trễ lần mở Notch đầu tiên (ms) | 25,10 ± 5,89 | 28,30 ± 8,83 |
| FFI mỗi truy vấn, tính cả giải phóng | 2 ± 0 | 2 ± 0 |
| DLL Rust Release (byte) | 19402752 ± 0 | 19402752 ± 0 |
| Build Rust Release có cache (ms) | 553,69 ± 48,49 | 487,44 ± 13,38 |

Cả hai lần đo ABI dùng cùng DLL có SHA-256 bắt đầu bằng `578614B61182AB1D`. Chênh lệch giữa hai lần phản ánh độ biến động của máy. Phép đo WPF bao gồm testhost và khởi tạo cửa sổ trong tiến trình. RAM đỉnh tăng khoảng 2,35%, thời gian mở cửa sổ và độ trễ UI cũng tăng ở lần đo sau. Một mẫu Loaded lên tới 1.751 ms. Giữa hai lượt có sửa vòng đời Settings và khung thông báo. Các số đo này chưa tách được tác động từng bản sửa.

## Vòng 1 và quyết định hoàn tác

Bản Release đã bật mức tối ưu 3, thin LTO, một codegen unit và strip. Biên FFI cần unwind để chặn panic. Đo qua ABI cho thấy chi phí tập trung ở truy vấn đầu khi Settings dựng chỉ mục từ 17 bộ ngôn ngữ.

Thử dùng lại dạng chữ thường Unicode trong lúc so sánh và gộp nhóm. Bản thử có lần tìm đầu 34,52 ± 0,79 ms, lô truy vấn nóng 7,604 ± 0,768 ms, DLL 19.401.728 byte, 2 lượt gọi FFI. Mã băm kết quả khớp trên tất cả truy vấn. Rust đạt 1.088 test kể cả ca Unicode mới. Hoàn tất đo sau 16 phút 14 giây. Đã đảo phần thay đổi chưa commit, gồm test riêng của thử nghiệm. Trung vị truy vấn nóng tăng 4,9%, nằm trong dao động của lô đo sau.

## Các commit sửa nền được giữ

- `82b89596` áp dụng cùng giới hạn độ mờ khi gán thuộc tính và khi tải cấu hình.
- `db9d575f` rút gọn các hàm native và sửa cách diễn đạt assertion để qua Clippy nghiêm ngặt.
- `fda3d37b` tôn trọng lựa chọn tắt quy đổi tiền tệ khi dịch trực tiếp.
- `084b1dba` giữ nội dung soạn thảo Spotlight khi WPF đóng cửa sổ con trước cửa sổ chủ.
- `170094aa` đợi cửa sổ chính có thể làm chủ trước khi tạo Settings ẩn.
- `4540a3ec` khởi tạo kích thước và đồng bộ khung đầu của thông báo thay thế.
- `fe6bcd8f` đồng bộ độ mờ của phần trăm pin và biểu tượng ngay khi khởi tạo.

Commit `822fb4a0` chứa sáu tệp giao diện và test đã thay đổi trước lúc bắt đầu. Commit này đã có trên nhánh con khi sửa nền.

## Kiểm chứng

Lượt đầu lỗi giới hạn độ mờ tại `idle_options_survive_reload_and_follow_the_selected_mode`, Clippy và rustfmt. Sau khi sửa Rust, bộ .NET đạt 4.100/4.110. Tái hiện được cửa sổ Settings còn sót bằng cách chạy nhóm hover trước nhóm đóng Settings. Sau các bản sửa, cả 55 ca hồi quy đều đạt.

Sau hoàn tác, bản Release Rust và bản test-hooks đều build thành công. 1.087 test Rust, Clippy (workspace và test-hooks), rustfmt, 93 test pipeline và kiểm tra export hai DLL đều đạt. Chạy lại ABI trên DLL vừa build cho cùng mã băm kết quả, lần tìm đầu 171,00 ± 5,69 ms.

Lượt .NET tiếp theo đạt 4.111/4.112. Test độ mờ pin phát hiện nhãn giữ độ mờ 1 khi biểu tượng giảm còn 0,45. Đã tái hiện trước khung hình đầu, sửa liên kết WPF ở `fe6bcd8f` và xác nhận 15/15 test pin cùng 18/18 test Performance và ArchitectureScale đạt. Build .NET Release với cảnh báo coi như lỗi đạt 0 cảnh báo, 0 lỗi. Số đo WPF trong bảng được ghi trước khi sửa liên kết pin.

## Cần duyệt

Có thể dành một lượt riêng cho bản thử chỉ mục với phép đo xen kẽ hai DLL và đo RAM trong lúc dựng chỉ mục. Giữ nguyên mô hình khóa, thứ tự nhóm, quy tắc Unicode và cơ chế xử lý panic khi so sánh.

## Chạy lại

Từ thư mục gốc trên Windows x64, dùng cache đã restore của dự án, Python 3, PowerShell và các toolchain hiện có. Chạy riêng từng lệnh đo khi máy rảnh. Script WPF tạo thư mục tạm và registry riêng trong `artifacts/`.

```powershell
cargo build --offline --locked --manifest-path rust/Cargo.toml --release -p vnotch-ffi -p vnotch-uninstall
cargo build --offline --locked --manifest-path rust/Cargo.toml --release -p vnotch-ffi --features test-hooks --target-dir rust/target/test-hooks -j 6 -q
dotnet build Tools/TestSupport/PerfSandboxHook/PerfSandboxHook.csproj -c Release --no-restore
dotnet build V-Notch.sln -c Release --no-restore -warnaserror -v:q -nr:false -p:DebugType=portable -p:DebugSymbols=true
python docs/perf/measure_native.py
& ./docs/perf/Measure-Window.ps1
$durations = foreach ($sample in 1..5) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    cargo build --offline --locked --manifest-path rust/Cargo.toml --release -p vnotch-ffi -p vnotch-uninstall -q
    if ($LASTEXITCODE -ne 0) {exit $LASTEXITCODE}
    $timer.Elapsed.TotalMilliseconds
}
$durations | ConvertTo-Json
```

Script Python nhận đường dẫn DLL tùy chọn để so sánh hai bản. Dùng giá trị giữa sau khi sắp xếp năm mẫu và độ lệch chuẩn với mẫu số 4.

---

# Báo cáo sửa nền và push — 09/12/2026

## Trạng thái hiện tại — tóm tắt 5 dòng

1. Đã chia bản sửa nền thành 18 commit trên `perf/overnight-audit`; người dùng yêu cầu push ngay vào `development` trước lượt full C# cuối.
2. Build Release C#/Rust, rustfmt và Clippy nghiêm ngặt xanh; không thêm/nâng dependency, tắt analyzer, hạ ngưỡng hay bỏ qua hook/CI.
3. 998 test Rust, 23 test pipeline Python, 3.464 kiểm tra C++, 17 locale và 88 tình huống update compatibility đã qua.
4. Sửa false crop ảnh và raw-mouse worker chạy nhầm desktop; 65 test input/UI qua cả với coverage, giữ nguyên assertion của các nhóm này.
5. Chưa xác nhận toàn bộ C#/coverage/CI xanh tại commit push; không có tối ưu hiệu năng được chứng minh bằng benchmark trước/sau.

## Số đo cập nhật

| Chỉ số | Trước | Sau sửa gần nhất |
| --- | --- | --- |
| Rust Release build | 411,80 s, qua | 267,17 s, qua; cache/tải khác nhau, không coi là tăng tốc |
| C# Release build | 51,37 s, lỗi xUnit2012 | 54,83 s, 0 warning/error; có PDB theo cấu hình CI |
| Clippy | Đỏ | Xanh, 13,65 s; `-D warnings -W clippy::perf` |
| rustfmt | Đỏ | Xanh |
| Rust tests | Chưa chạy ở lượt nền | 998/998; 93,71 s gồm compilation |
| Python / C++ / locale | Python 23 qua; phần còn lại chưa chạy | 23/23; 3.464 checks; 17 locale × 1.295 key |
| Update compatibility | Probe beta thiếu 2 interop, 4 lỗi compile | 88 tình huống qua, dùng payload giả không được thực thi |
| Full C# chia shard gần nhất | Không build được test | 3.918/3.929 qua, 11 lỗi trước sửa desktop; chưa chạy lại toàn bộ sau sửa |
| Input/UI hồi quy sau sửa | 11 lỗi ở lượt shard | 65/65 xanh cả với coverage; 56 s test / 61,26 s wall |
| Artwork/crop | False positive + 3 regression của bản thử | 52/52 xanh, giữ fixture mixed-contrast 320px |
| Timing benchmark chạy riêng | Enumeration đỏ khi tranh CPU | 14/14 xanh ở lượt riêng; giữ nguyên thresholds/iterations |
| Native DLL | 19.404.800 byte | 19.405.824 byte |
| Uninstaller | 628.736 byte | 628.736 byte |

Rust gồm core 492, golden 92, FFI 408, download loopback 3, uninstall 3. Startup/RAM đã đo ở lượt trước được giữ trong phần lịch sử phía dưới; chưa đo lại sau bản sửa cuối và không phải cold start ứng dụng thật.

DLL Release và DLL trong test output có cùng SHA-256 `221D4C1A1942A25F4C3078835404E3F076B9A1B475F7A5AD960696FB7FD6D6FE`. Build C# cuối có chỉnh sửa giao diện song song trong working tree (`StatusMenuMorphTests`, `MainWindow.StatusMenuMotion`, `SettingsWindow.xaml`, `SettingsWindow.xaml.cs`); chúng không thuộc các commit sửa nền này. CI sau push cần kiểm chứng chính xác cây mã đã commit. Commit smart crop `afea381e` đã có trên remote và được fast-forward giữ nguyên lịch sử.

## Bản sửa bổ sung và thử nghiệm

- Heuristic 4 góc đồng nhất đã bỏ vì làm hỏng 3 fixture. Bản thay thế cho phép một góc nhiễu do resampling, giữ fixture và sửa letterbox đỏ→xanh.
- Test native mới chứng minh worker chuột nằm trên `Default` dù luồng gọi thuộc desktop test riêng. Sửa worker gắn vào desktop của luồng gọi trước khi tạo HWND; 65 test liên quan xanh mà không đổi assertion. Các lỗi tóm tắt/media trong lượt shard cũng biến mất sau sửa này.
- Bổ sung hai file interop có sẵn vào probe update compatibility; không dùng stub để vượt lỗi compile.
- Coverage lượt đầu thiếu PDB ứng dụng do profile Release bỏ symbols. Đã build lại bằng `DebugType=portable`, `DebugSymbols=true` giống CI; report của lượt 65 test đã chứa ứng dụng. Chưa chạy đủ suite để kết luận cổng 70% đạt.
- Restore probe offline ban đầu thiếu SDK reference; đã dùng nguồn package local có sẵn và cache trong repo, không tải/nâng dependency.

## Commit sửa nền

- `f44a48ce` — style(rust): restore rustfmt compliance (rustfmt clean)
- `756f5441` — fix(test): use the equivalent xUnit collection assertion (build: 0 warnings)
- `619ec9d0` — fix(lyrics): preserve whole-second timestamps and edition identity (998 native tests pass)
- `3401fc99` — fix(imaging): reject open letterbox contours without losing inset covers (52 image tests pass)
- `f3e467c5` — refactor(core): split layout and crop helpers for strict Clippy (Clippy: 0 warnings)
- `00062489` — fix(files): keep atomic replacement working beyond MAX_PATH (long-path regression passes)
- `7da9b9ac` — fix(setup): resolve the system directory and verify native cleanup bootstrap (998 native tests pass)
- `1f1725ca` — fix(isolation): keep registry fixtures private and mouse workers on the caller desktop (65 input/UI tests pass)
- `354e49bf` — refactor(native): split network and battery helpers for strict Clippy (Clippy: 0 warnings)
- `71c8369e` — refactor(native): split lyric and HTTP helpers for strict Clippy (Clippy: 0 warnings)
- `6c918180` — refactor(native): satisfy remaining FFI and storage analyzer checks (998 native tests pass)
- `db01cae6` — fix(ui): retain resized blur snapshots outside the previous layout slot (pixel regressions pass)
- `67a7be3c` — fix(spotlight): propagate history deletion failures as IO errors (deletion failure regression passes)
- `27780f12` — fix(locales): remove duplicate keys without changing effective translations (17 locales x 1295 keys pass)
- `d0a42d18` — test(ui): align fixtures with existing menu order and pulse state (UI regression tests pass)
- `b68a5c04` — test(perf): run timing benchmarks in the existing isolated category (14 isolated timing tests pass)
- `5bb31de5` — test(perf): add an isolated startup and memory measurement fixture (3 startup/RAM samples)
- `ae6ac374` — fix(ci): include current setup interop in update compatibility probes (88 compatibility scenarios pass)

## Việc chưa làm và cách chạy tiếp

Người dùng yêu cầu push ngay nên không đợi full C#, Performance/ArchitectureScale và CI cuối. Giữ nguyên cổng coverage 70% và DesktopIntegration guard. Không ghi “all green” khi chưa có bằng chứng. Các ứng viên hiệu năng chưa đo vẫn ở [audit.md](audit.md).

Lệnh tái chạy chi tiết và bằng chứng gốc nằm trong phần lịch sử dưới đây. Với coverage, bổ sung `-p:DebugType=portable -p:DebugSymbols=true` khi build C#. Chạy bốn shard bằng `Tools/Invoke-TestShard.ps1 -ShardIndex <0..3> -TotalShards 4 -CollectCoverage -ResultsDirectory <run>/shard-<n> -BaseFilter 'Category!=DesktopIntegration&Category!=Performance&Category!=ArchitectureScale'`, sau đó `Tools/Assert-Coverage.ps1 -ResultsDirectory <run> -MinimumLinePercent 70 -AllProductionAssemblies`. Khi không còn compilation/shard, chạy riêng filter `Category=Performance` và `Category=ArchitectureScale`.

Bằng chứng mới ở `artifacts/perf-green-20261209` và các lượt `green-*` dưới `artifacts/perf-resume-20261209`; artifacts bị gitignore. Hook HKCU chỉ cô lập registry của process, không phải sandbox OS. Không dùng API đổi Known Folder. Sự cố ngoài repo ở lượt trước và việc khôi phục được giữ nguyên bên dưới.

---

## Lịch sử bàn giao trước khi tiếp tục sửa nền

**Phần dưới là bản ghi cũ tại commit `281675b2`; các trạng thái “chưa commit”, “lỗi còn lại” và “không push” ở đây mô tả thời điểm đó, không thay thế trạng thái cập nhật phía trên.**

# Báo cáo bàn giao — 09/12/2026

## Tóm tắt 5 dòng

1. Làm trên `perf/overnight-audit` từ `development` tại `d49bf8ea`; không push/deploy, sửa lịch sử hay đổi dependency/analyzer.
2. Đã sửa nhiều lỗi nền; build C#/Rust, lint Rust và phần test Rust đã kiểm chứng xanh, nhưng chưa đạt cổng C# đầy đủ xanh.
3. Lượt headless gần nhất chạy 3.933 case: 3.929 qua, 4 lỗi; chưa chạy 14 case nhóm Performance/ArchitectureScale riêng của lượt đó.
4. Đã bỏ bản sửa ảnh gây 3 regression; chưa có tối ưu hiệu năng được giữ hoặc benchmark trước/sau hoàn chỉnh.
5. Chốt theo yêu cầu “wrap up”; các sửa mã còn là bản nháp chưa commit vì chưa đạt kiểm chứng toàn bộ. Cần tiếp tục trước khi merge.

## Kết quả thực tế

| Chỉ số | Nền ban đầu / trước sửa | Bằng chứng mới nhất | Giới hạn |
| --- | --- | --- | --- |
| Build C# Release | xUnit2012 chặn build, 51,37 s | 0 warning/error, 15,97 s | Incremental, không phải so sánh cold build |
| Build Rust Release | Thành công, 411,80 s | Thành công, 368,98 s | Bản trước khi bỏ thử nghiệm ảnh; chưa rebuild Release sau rollback |
| Clippy workspace/all-targets + perf | Đỏ | Xanh trước rollback 36,55 s; kiểm tra cuối sau rollback xanh 23,94 s | Không tắt hoặc hạ mức analyzer |
| Rust unit/golden | Hai lỗi lyrics trong lượt core đầu: 487 qua / 2 lỗi | Kiểm tra cuối sau rollback: core 490 + golden 92, FFI 407, download loopback 3, uninstall 3; tổng 995 case xanh | Core 21,39 s, FFI 34,49 s chưa gồm compile; `wrap-native-tests.log` |
| Test Python/CI | 23/23 qua, 4,04 s | 23/23 qua, 3,35 s | Không phải test sản phẩm |
| Test C# đầy đủ đầu tiên | 3.929 qua / 17 lỗi / 3.946 case | Các nhóm sửa riêng: 53/53 qua | Bổ sung 1 probe startup sau lượt này |
| Test C# chia shard gần nhất | Chưa có | 3.929 qua / 4 lỗi / 3.933 case, không skip | 14 case Performance/ArchitectureScale chưa chạy ở lượt này; không gọi đây là full suite xanh |
| Translation chunk C++ | Chưa chạy | Build MSVC thành công; 3.464 sentence/chunk checks qua | Không cài compiler hay dependency mới |
| vnotch_rust.dll | 19.404.800 byte | 19.402.240 byte | Artifact trước rollback ảnh; không tuyên bố cải thiện kích thước |
| Uninstaller | 628.736 byte | 628.736 byte | Không đổi |
| Startup fixture WPF, 3 mẫu | Chưa đo | Loaded 1.070,17 / 455,70 / 407,61 ms | Trong process test host, desktop riêng; không phải cold start ứng dụng phát hành |
| Working set fixture | Chưa đo | 231.837.696 / 144.244.736 / 158.810.112 byte | Gồm test host; không đo GPU hoặc leak dài hạn |
| Private memory fixture | Chưa đo | 139.853.824 / 147.091.456 / 155.312.128 byte | Chưa có mẫu sau tối ưu |
| Benchmark Criterion | Chưa chạy | Chỉ biên dịch harness; dừng khi người dùng yêu cầu chốt | Không có số đo tăng tốc |

Các thời gian là wall clock trên máy này, có cache và có tải đồng thời ở một số lượt. Không dùng chúng để tuyên bố tăng tốc build. Số đo storage cũ từ test scale được giữ trong artifacts để tham khảo, không thay cho một lượt baseline/sau tối ưu đồng điều kiện.

## Những sửa mã còn trong working tree

- Chuyển assertion `Any` sang `Assert.Contains` tương đương để sửa xUnit2012. Dọn rustfmt và tách helper/private fixture theo giới hạn Clippy; không đổi cấu hình lint hay ABI.
- LRC chấp nhận timestamp nguyên giây `[00:01]`; scorer JSON không đánh đồng Remix với bản gốc sau normalization. Các kỳ vọng test cũ được giữ.
- `ReplaceFileW` dùng extended absolute path khi vượt MAX_PATH, giữ atomic backup và xử lý lỗi; ca hồi quy đường dẫn dài đã tái hiện đỏ rồi xanh.
- Lấy đường dẫn System32 từ Win32 thay vì tự ghép sai case; wrapper clear-history trả IOException khi native báo thất bại, vẫn giải phóng buffer.
- Blur wave dùng clip snapshot thay vì layout slot cũ khi resize; các pixel test được giữ và nhóm test riêng đã qua.
- Bỏ 204 key locale trùng, giữ giá trị last-wins hiệu lực; dịch 5 chuỗi Hindi thiếu. Kiểm tra đủ 17 locale, 1.295 key, order/placeholder qua; bằng chứng `locale-repair-proof.json`.
- Fixture/test bám thiết kế sẵn có: chọn row airplane theo header thay vì vị trí title; settings menu có dấu ellipsis; fixture pulse reveal status bar, kiểm tra hồi phục resting color và opacity; spacing đo theo thứ tự render với nguyên ngưỡng. Không đổi layout sản phẩm.
- Test bootstrap cleanup kiểm tra worker Rust và DLL bootstrap thay vì tìm implementation PowerShell cũ. Test manifest và giữ file bị người dùng sửa vẫn nguyên vẹn.
- Thêm tùy chọn root fixture search trong repo, hook HKCU riêng cho process và probe startup/RAM dùng fixture có sẵn. Không dùng dữ liệu người dùng làm benchmark.

Các sửa trên chưa được commit thành bản vá sản phẩm vì bộ kiểm chứng cuối chưa xanh. Không coi số test qua là bằng chứng mọi sửa mã đã sẵn sàng merge.

## Commit và tác động

- `8cf521b8` — `docs(perf): record failed baseline (Rust 411.80s; C# test gate 7.70s)`: báo cáo lượt đầu bị chặn; không sửa sản phẩm.
- Commit bàn giao tài liệu của lượt này chỉ cập nhật `docs/perf/{baseline,audit,REPORT}.md`; số đo mới nhất: 3.933 case C# chạy, 4 lỗi trong bản thử nghiệm. Không chứa sửa mã sản phẩm. Xem SHA bằng `git log -2 --oneline -- docs/perf`.
- Chưa có commit tối ưu. Những sửa mã đang nằm trong working tree, cần chia commit sau khi đạt build/lint/test xanh theo hàng rào ban đầu.

## Thử nghiệm đã bỏ và lỗi còn lại

1. **Nhận diện ảnh:** kiểm tra tính liên tục góc ngoài sửa được false positive letterbox, nhưng làm hỏng 3 ca mixed-contrast decode 320 px. Đã bỏ đúng thuật toán mới cùng test Rust thêm riêng cho thử nghiệm; các test C# cũ vẫn nguyên. Vẫn cần sửa ca letterbox gốc. Log đỏ của ca thêm mới được giữ ở `artwork-before.log`; `artwork-after.log` chỉ là kết quả unit chưa đủ. Sau rollback chưa chạy lại C# hoặc build Release; DLL Release/test output còn chứa thử nghiệm cũ và phải rebuild trước khi dùng.
2. **Process enumeration:** timing test thất bại khi chạy cùng compilation/shards: optimized 7,65 ms, legacy 4,86 ms; allocation lần lượt 201 KB và 17.859 KB. Đã thử gắn category Performance để chạy riêng nhưng chưa kiểm chứng xong nên bỏ metadata đó khi chốt. Ngưỡng, assertions và số vòng test được giữ nguyên. Cần chạy riêng trong máy ít tải trước khi kết luận lỗi sản phẩm.
3. **Cô lập OS:** restricted token không khởi động được .NET, đã bỏ. Không dùng đường vòng tắt guard desktop.
4. **Lượt test cũ** dừng sau khi phát hiện expectation bootstrap đã lỗi thời; bản sửa được build và có trong lượt chia shard sau đó. Không dùng lượt bị dừng làm bằng chứng xanh.

Các thử nghiệm chưa commit được hoàn nguyên bằng hunk trong working tree, không có `git revert` commit vì chưa tạo commit thử nghiệm. Không rewrite/reset lịch sử.

## Sự cố ngoài repo và khôi phục

Một thử nghiệm `SHSetKnownFolderPath` vượt qua override HKCU của process, đổi AppData/Roaming thật sang artifact. Không có dữ liệu được di chuyển. Đã khôi phục cả `User Shell Folders/AppData` và `Shell Folders/AppData`; process mới xác nhận lại `C:\Users\w00t\AppData\Roaming`. Đây là vi phạm hàng rào, không được gọi là sandbox thành công. Bằng chứng: `roaming-rollback.json`. Source hook giữ lại không gọi API đó; sentinel không xuất hiện ở HKCU thật.

Đã bỏ 51 grant RESTRICTED_CODE explicit trong đúng thư mục artifact của lượt này. Không đổi ACL ngoài repo. Kiểm tra cuối các file còn tồn tại được lưu ở `handoff-safety-check.json`; các file fixture bị xóa trong lúc quét dọn trước đó là race cleanup, không phải quyền còn được giữ.

## Phần chưa làm và đề xuất

- Hoàn tất nền: sửa nhận diện letterbox mà giữ mọi fixture ảnh, chạy timing benchmark riêng, rồi full headless gồm Performance và ArchitectureScale. Chỉ sau đó chia commit sửa nền.
- CPU/allocation: đo `lyrics_normalize_for_matching` và M10; phân tích thấy tạo nhiều chuỗi/NFD cả với ASCII, nhưng chưa có số đo đủ để giữ fast path.
- Chưa sửa lock, async, storage/cache, tần suất UI, dependency/features hay release profile vì chưa có bằng chứng trước/sau. Ưu tiên/rủi ro ở [audit.md](audit.md).
- DesktopIntegration chưa chạy: guard repo chỉ cho máy Windows CI dùng một lần; không giả mạo runner để tác động audio/browser/hardware trên máy cá nhân.
- Không đủ bằng chứng về startup ứng dụng thật, tải mạng thật, GPU/RAM dài hạn hoặc rò rỉ. Không có tuyên bố cải thiện >5%.

## Cách kiểm chứng và tái chạy benchmark

Các lệnh dưới đây cần chạy từ repo. Restore project/dependency đã có, không nâng hoặc thêm package. TEMP/TMP phải ở repo; không dùng `scripts/c.ps1` toàn bộ trong phạm vi không gọi dịch vụ thật.

```powershell
$perfRoot = Join-Path $PWD 'artifacts/perf-followup'
New-Item -ItemType Directory -Path "$perfRoot/tmp", "$perfRoot/empty-nuget" -Force
$env:TEMP = "$perfRoot/tmp"; $env:TMP = $env:TEMP
$env:DOTNET_CLI_HOME = "$perfRoot/cli"
$env:DOTNET_CLI_TELEMETRY_OPTOUT = '1'
$env:MSBUILDDISABLENODEREUSE = '1'
$env:HTTP_PROXY = 'http://127.0.0.1:9'
$env:HTTPS_PROXY = $env:HTTP_PROXY; $env:ALL_PROXY = $env:HTTP_PROXY
$env:NO_PROXY = 'localhost,127.0.0.1,::1'
$env:CLAUDE_CONFIG_DIR = "$perfRoot/claude"
cargo fmt --manifest-path rust/Cargo.toml --all -- --check
cargo clippy --manifest-path rust/Cargo.toml --workspace --all-targets --offline --locked -- -D warnings -W clippy::perf
cargo test --manifest-path rust/Cargo.toml -p vnotch-core --offline --locked
# Dùng Python đã có: tạo hive trong artifacts; không ghi HKCU thật.
python Tools/TestSupport/create_registry_hive.py "$perfRoot/ffi.hiv"
$env:VNOTCH_TEST_HKCU_HIVE = "$perfRoot/ffi.hiv"
cargo test --manifest-path rust/Cargo.toml -p vnotch-ffi -p vnotch-uninstall --offline --locked -- --test-threads=1
cargo build --manifest-path rust/Cargo.toml --release -p vnotch-ffi -p vnotch-uninstall --offline --locked
dotnet build V-Notch.sln -c Release --no-restore -warnaserror -nologo -v:q -m -nr:false
dotnet restore Tools/TestSupport/PerfSandboxHook/PerfSandboxHook.csproj --source "$perfRoot/empty-nuget"
dotnet build Tools/TestSupport/PerfSandboxHook/PerfSandboxHook.csproj -c Release --no-restore -warnaserror
$env:DOTNET_STARTUP_HOOKS = Join-Path $PWD 'Tools/TestSupport/PerfSandboxHook/bin/Release/net10.0-windows/PerfSandboxHook.dll'
$env:VNOTCH_QA_ARTIFACT_DIR = $perfRoot
$env:VNOTCH_PERF_SANDBOX = "$perfRoot/managed-hives"
$env:VNOTCH_QA_SEARCH_ROOT = "$perfRoot/search-fixtures"
$env:VNOTCH_SCALE_RESULTS = "$perfRoot/scale"
dotnet test Tests/VNotch.Tests.csproj -c Release --no-build --no-restore --filter 'Category!=DesktopIntegration' --logger 'trx;LogFileName=full.trx' --results-directory "$perfRoot/results" --blame-hang-timeout 180s
```

Chỉ đo Criterion khi cổng nền đã xanh và không có compilation/test khác chạy cùng. Giữ cùng cấu hình, tải máy và dữ liệu cho hai lượt; thư mục tạm đã đặt trong repo. Các benchmark hiện có dùng dev-dependency Criterion, không thêm vào build sản phẩm.

```powershell
Remove-Item Env:DOTNET_STARTUP_HOOKS -ErrorAction SilentlyContinue
$env:CRITERION_HOME = "$perfRoot/criterion"
$env:APPDATA = "$perfRoot/appdata"; $env:LOCALAPPDATA = "$perfRoot/localappdata"
cargo bench --manifest-path rust/Cargo.toml -p vnotch-bench --offline --locked -j 2 -- --save-baseline repaired --warm-up-time 0.2 --measurement-time 1 --sample-size 10 --noplot
# Sau một thay đổi đã kiểm chứng, đo lại cùng tham số:
cargo bench --manifest-path rust/Cargo.toml -p vnotch-bench --offline --locked -j 2 -- --baseline repaired --warm-up-time 0.2 --measurement-time 1 --sample-size 10 --noplot
```

M01 đặt warmup/sample riêng trong code nên các cờ chung không thay mọi target. Chạy ba lượt mục tiêu nếu cần phân biệt nhiễu; chỉ giữ cải thiện có ý nghĩa theo ngưỡng người dùng. Bản nháp mã và runner cô lập chưa được commit, vì vậy cần giữ working tree này để tái chạy đầy đủ.
