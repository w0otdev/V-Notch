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
