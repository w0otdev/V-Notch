# Báo cáo audit hiệu năng — 09/12/2026

## Tóm tắt 5 dòng

1. Đã tạo nhánh perf/overnight-audit từ development tại d49bf8ea; không push/deploy hay sửa lịch sử Git.
2. Build Release Rust thành công trong 411.80 giây; 23 test pipeline Python xanh trong 4.04 giây.
3. Build/test C# nền thất bại vì xUnit2012 tại Tests/MainWindowAnimationHelperTests.cs:107; chưa chạy test case C# nào.
4. Clippy và kiểm tra format Rust cũng đỏ trước mọi thay đổi; đã dừng tối ưu theo hàng rào bắt buộc.
5. Chỉ lưu báo cáo và bằng chứng nền; không sửa mã ứng dụng/test/dependency, không có cải thiện hiệu năng được tuyên bố.

## Trước/sau

| Chỉ số | Trước sửa | Sau sửa | Diễn giải |
| --- | ---: | --- | --- |
| Rust Release build | 411.7958410 s, exit 0 | Chưa đo | Dừng sớm, không có bản vá sản phẩm |
| .NET solution Release build | 51.3720114 s, exit 1 | Chưa đo | xUnit2012 chặn test project |
| Clippy + clippy::perf | 63.1687528 s, exit 101 | Chưa đo | Lỗi nền có sẵn |
| Rust format check | 8.0867750 s, exit 1 | Chưa đo | Không tự format toàn repo |
| Test pipeline | 4.0394335 s, 23/23 xanh | Chưa đo | Test công cụ CI, không đại diện test ứng dụng |
| Lệnh test C# Release | 7.7028045 s, exit 1 | Chưa đo | Biên dịch thất bại, 0 case chạy |
| Thử python3 PATH | 0.1346202 s, exit 9009 | Không áp dụng | Alias Store; đã dùng Python có sẵn thành công |
| vnotch_rust.dll | 19,404,800 byte | Chưa đo | Artifact Rust build nền |
| vnotch-uninstall.exe | 628,736 byte | Chưa đo | Artifact Rust build nền |
| Benchmark thao tác chính | Chưa chạy | Chưa đo | Dừng tại cổng test nền |
| Startup/RAM/CPU ứng dụng | Chưa đo | Chưa đo | Dừng sớm; cần môi trường đo cô lập |

Các thời gian là một lần wall clock, có cache không kiểm soát và một số kiểm tra độc lập chạy đồng thời; không phải số đo cold build hoặc latency người dùng. Chi tiết cấu hình, thời điểm và log: [baseline.md](baseline.md).

## Commit và tác động

- Commit tài liệu chứa báo cáo này: **docs(perf): record failed baseline (Rust 411.80s; C# test gate 7.70s)**. Thêm baseline.md, audit.md và REPORT.md; không đổi hành vi sản phẩm, API, dữ liệu hoặc UI. Không có số đo tăng tốc.
- Không có commit tối ưu code. Xem SHA chính xác của commit tài liệu bằng:

~~~powershell
git log --oneline d49bf8ea..perf/overnight-audit -- docs/perf
~~~

Ba file báo cáo được add rõ đường dẫn với -f vì gitignore hiện loại docs/perf và Markdown mới. Không đổi quy tắc ignore và không add artifact/test output khác.

## Thay đổi đã thử nhưng revert

Không có. Chưa sửa code nên không phát sinh lần thử sửa lỗi hay git revert. Điều kiện dừng nền đỏ được ưu tiên trước bước cải thiện và kiểm chứng cuối; không chạy lại build/lint/test sau khi chỉ viết tài liệu.

## Phát hiện chưa làm và đề xuất

- **Blocker chính:** xUnit2012 ở dòng 107 của MainWindowAnimationHelperTests.cs. Lượt tiếp theo có thể sửa dạng assertion theo analyzer, giữ nguyên điều kiện kiểm tra. Lượt này giữ nguyên test theo yêu cầu dừng sớm.
- **Lint nền:** Clippy báo lỗi ở vnotch-core lib và lib test; rustfmt báo nhiều file chưa đúng format. Nên xử lý riêng để tránh trộn refactor/format với tối ưu. Không tắt analyzer, đổi warning policy hay giả lập kết quả xanh.
- **Toàn bộ test suite:** có test ghi registry HKCU ngoài repo. Cần môi trường/VM được phép chứa các tác dụng phụ đó trước khi xác nhận full suite; không chạy trực tiếp trong lượt này.
- **Startup/RAM:** MemoryProbe hiện dùng service container thật và cấu hình người dùng. Cần chặn dịch vụ/network thật và cô lập dữ liệu trước khi đo, tránh vượt hàng rào an toàn.
- **Hotspot hiệu năng:** chưa có profile/benchmark để xác nhận, nên chưa xếp hạng hoặc áp dụng tối ưu. [audit.md](audit.md) phân biệt rõ blocker và phần chưa khảo sát.

## Tái chạy kiểm tra nền và benchmark

Các lệnh dưới là hướng dẫn cho lượt sau; **chưa chạy benchmark trong lượt này**. Chỉ tiếp tục sau khi blocker nền đã được giải quyết và phạm vi test có tác dụng phụ đã được cô lập. Chạy từ thư mục repo, giữ nguyên dependency lockfile.

Thiết lập đầu ra tạm trong repo:

~~~powershell
$perfDir = Join-Path $PWD 'artifacts/perf-overnight-20261209'
New-Item -ItemType Directory -Force -Path $perfDir,(Join-Path $perfDir 'tmp'),(Join-Path $perfDir 'cli') | Out-Null
$env:TEMP = Join-Path $perfDir 'tmp'
$env:TMP = $env:TEMP
$env:DOTNET_CLI_HOME = Join-Path $perfDir 'cli'
$env:DOTNET_SKIP_FIRST_TIME_EXPERIENCE = '1'
$env:DOTNET_CLI_TELEMETRY_OPTOUT = '1'
$env:DOTNET_NOLOGO = '1'
$env:DOTNET_GENERATE_ASPNET_CERTIFICATE = 'false'
$env:MSBUILDDISABLENODEREUSE = '1'
$env:CARGO_NET_OFFLINE = 'true'
$env:PYTHONDONTWRITEBYTECODE = '1'
~~~

Các cổng đã thực sự gọi:

~~~powershell
cargo build --manifest-path rust/Cargo.toml --offline --locked --release -p vnotch-ffi -p vnotch-uninstall
dotnet build V-Notch.sln --configuration Release --no-restore -warnaserror -nologo -v:q -m -nr:false
cargo clippy --manifest-path rust/Cargo.toml --offline --locked --workspace --all-targets -- -D warnings -W clippy::perf
cargo fmt --manifest-path rust/Cargo.toml --all -- --check
dotnet test Tests/VNotch.Tests.csproj --configuration Release --no-restore -warnaserror -nologo -v:minimal -nr:false --results-directory artifacts/perf-overnight-20261209/tests
& 'C:/Users/w00t/.cache/codex-runtimes/codex-primary-runtime/dependencies/python/python.exe' -m unittest discover -s .github/scripts -p 'test_*.py'
~~~

Để đo thời gian tương tự, bọc từng lệnh bằng Diagnostics.Stopwatch và ghi ngay LASTEXITCODE; giữ log stdout/stderr. Không dùng --no-build với binary cũ để thay cổng test đang lỗi.

Repo đã có Criterion 0.7 trong dev-dependencies của vnotch-bench và 15 target. Ví dụ workload thuần tính toán đã đọc mã, không cần thêm dependency:

~~~powershell
# Chỉ chạy sau khi baseline xanh; hiện chưa có kết quả các lệnh này.
cargo bench --manifest-path rust/Cargo.toml --offline --locked -p vnotch-bench --bench m01_foundation -- --save-baseline overnight-before
cargo bench --manifest-path rust/Cargo.toml --offline --locked -p vnotch-bench --bench m10_media_lyrics -- --save-baseline overnight-before
# Sau một bản vá tối thiểu đã được kiểm chứng:
cargo bench --manifest-path rust/Cargo.toml --offline --locked -p vnotch-bench --bench m01_foundation -- --baseline overnight-before
cargo bench --manifest-path rust/Cargo.toml --offline --locked -p vnotch-bench --bench m10_media_lyrics -- --baseline overnight-before
~~~

Đầu ra Criterion mặc định: rust/target/criterion. Đọc mã các target còn lại trước khi chạy: một số benchmark/test có I/O hoặc gọi API hệ điều hành. Giữ cùng workload, máy, nguồn điện và cấu hình build để so sánh; chỉ giữ bản vá đạt >5% hoặc lợi ích bộ nhớ/độ trễ rõ ràng, đồng thời kiểm chứng hành vi còn xanh.

## Bàn giao

Đã dừng đúng nhánh điều kiện nền đỏ của nhiệm vụ. Bước audit đầy đủ, tối ưu và benchmark cuối chưa được thực hiện. Không có tuyên bố rằng hiệu năng hoặc toàn bộ test suite đã đạt yêu cầu. Các log gốc vẫn nằm dưới artifacts/perf-overnight-20261209 trong repo; báo cáo lưu các số đo và lỗi thiết yếu ngay cả khi không mang theo thư mục artifact.
