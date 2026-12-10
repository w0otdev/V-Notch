# Kiểm chứng sửa lỗi V-Notch · 10/12/2026

## Phạm vi

Đã triển khai bản sửa cho 15 ID trong REVIEW-2026-12-10.md. Ba agent xử lý ba hàng công việc tuần tự, mỗi hàng gồm năm ID. Windows từ chối ghi từ các tiến trình agent, nên phiên chính áp dụng các bản vá và chạy kiểm chứng tích hợp.

HEAD lúc bắt đầu là `6a705f928994085b842c25efedace47db7886353`. Bản sửa được giữ ở working tree. Index của repo gốc rỗng. Bộ kiểm chứng dùng clone local độc lập trong thư mục tạm. Trong lúc kiểm thử, công việc đồng thời tạo commit `e685967b3100b11b103106bc68705516f4318dec`, chỉ thay đổi `Tests/ReleaseFeedIntegrationTests.cs` và `.github/workflows/desktop-integration.yml`. Bản xuất cuối tích hợp commit này cùng 38 đường dẫn sửa review. Bộ xUnit rộng chạy trên baseline trước commit đồng thời, sau đó phần release-feed được build và kiểm riêng trên bản tích hợp. Phiên chính và ba agent review không tạo commit hay push.

## Đối chiếu từng vấn đề

| ID | Bản sửa và bằng chứng | Hồi quy |
|---|---|---|
| CLIP-01 | Hash nội dung snapshot đã lưu, gồm byte ZIP của thư mục, trước khi dedup. `rust/crates/vnotch-core/src/clipboard/store.rs:967`. | `Tests/ClipboardImportSecurityTests.cs:66` kiểm file và thư mục sửa cùng độ dài, giữ timestamp, copy lại giống hệt và đổi tên thành viên. |
| CLIP-02 | Đổi tên entry thành tombstone trước khi bỏ index. Retry và startup dọn tombstone còn sót. `rust/crates/vnotch-core/src/clipboard/store.rs:1482`. | `Tests/ClipboardEmptyTrayTests.cs:62` kiểm Delete và Empty Tray khi file bị khóa rồi nhả khóa. |
| SEC-01 | `serde_json` tối thiểu 1.0.157, cập nhật lockfile. Tắt feature mặc định không sử dụng của postcard và cập nhật các phiên bản bị yanked. `rust/Cargo.toml:144`, `rust/Cargo.lock:1935`. CI chạy Cargo audit ở `.github/workflows/ci.yml:148`. | Audit mới trả 0 lỗ hổng, 0 cảnh báo. `.github/scripts/test_pipeline_checks.py:20` bảo vệ mức phiên bản đã vá. |
| REL-01 | Changelog được đưa vào tập tệp nguồn. Parser nhận cả heading lịch sử V-Notch và heading có ngoặc. Release preflight đọc notes trước đóng gói. `.gitignore:82`, `.github/scripts/release_version.py:84`, `.github/workflows/release.yml:65`. | Test đọc changelog thật ở `.github/scripts/test_release_version.py:45` và CLI notes stable/beta trên cây nguồn sạch. |
| DATA-01 | Đóng và flush Spotlight trước khi DI dispose kho chat. Lưu lại task flush khi host đóng sớm, bổ sung đường thoát WPF trực tiếp. `Controllers/SpotlightController.cs:150`, `Windows/MainWindow.xaml.cs:687`, `App.xaml.cs:408`. | `Tests/SpotlightAiPresentationTests.cs:28` mở lại draft sau cả hai thứ tự đóng host. |
| DATA-02 | Export save đồng bộ nhận kết quả của chính snapshot từ actor. C# chạy trên worker và hoàn tất bằng kết quả đó. `rust/crates/vnotch-ffi/src/sys/m09/chat_repo.rs:182`, `Services/Spotlight/SpotlightChatStore.cs:69`. | `rust/crates/vnotch-ffi/src/exports/m09/tests.rs:467` kiểm hàng UI đầy và lỗi ghi rồi retry. `Tests/ArchitecturePersistenceTests.cs:108` chặn dispatcher rồi ghi hai lần. |
| DATA-03 | Export JSON mới cho dữ liệu message có Gemini parts. Định dạng dữ liệu lưu trên đĩa được đọc qua store hiện hữu. `Interop/ChatRepoHandle.cs:38`, `rust/crates/vnotch-ffi/src/exports/m09/chat_abi.rs:95`. | `Tests/ArchitecturePersistenceTests.cs:66` kiểm parts lồng, parts rỗng và incomplete flag. Test ở dòng 96 kiểm lịch sử cũ thiếu trường Gemini. |
| COR-01 | Cập nhật LastRunVersion trên snapshot thuộc MainWindow, cùng snapshot đã resolve monitor. `Windows/MainWindow.xaml.cs:498`, `App.xaml.cs:203`. | `Tests/MainWindowDependencyTests.cs:78` mở lại settings thật và kiểm cả monitor ID lẫn version. |
| COR-02 | Tray restart chuyển quyền cleanup cho đường shutdown sau khi tạo process thành công. Thêm seam thay thế Process.Start để kiểm lỗi. `Windows/MainWindow.xaml.cs:2505`, `App.xaml.cs:443`. | `Tests/MainWindowDependencyTests.cs:126` kiểm trả null và ném lỗi, xác nhận icon và module vẫn hoạt động. |
| BUILD-01 | Cả hai đường build installer đều stage Lite runtime. Kiểm đủ sáu DLL trong output trước ký. `scripts/b.ps1:76`, `:253`. | `.github/scripts/test_translation_runtime_build.py:30` kiểm wiring. Build runtime thật bị chặn bởi thiếu C++ Build Tools. |
| TEST-01 | CI và script local chạy FFI với `--tests --locked`. `.github/workflows/ci.yml:158`, `scripts/c.ps1:318`. | Ba test `native_download` đã chạy đạt. `.github/scripts/test_pipeline_checks.py:29` kiểm target tích hợp có trong gate native. |
| MAINT-01 | Hai cửa sổ gọi cùng phương thức hình học shader. `Controllers/LiquidGlassRefractionEffect.cs:17`, `Windows/MainWindow.LiquidGlass.cs:544`, `Windows/SpotlightWindow.LiquidGlass.cs:520`. | `Tests/GlassBackdropAlignmentTests.cs:49` kiểm DPI, capture origin thiếu một trục và fallback. |
| PERF-01 | Bỏ bảng waiter theo chat ID khi chuyển save sang phản hồi trực tiếp. `Services/Spotlight/SpotlightChatStore.cs:69`. | `Tests/ArchitecturePersistenceTests.cs:136` kiểm 12 ID đã xóa được GC thu hồi trong khi store vẫn mở. |
| PERF-02 | Hàng settings có 32 slot. Chờ dung lượng trước khi clone và nhận snapshot, giữ thứ tự producer bằng gate. `Services/SettingsService.cs:41`, `:100`. | `Tests/SettingsServiceAsyncTests.cs:141` giữ mutex ghi, lấp đầy hàng, kiểm producer tiếp theo đợi và giá trị cuối được lưu đúng. |
| DOC-01 | README mô tả stable tag khớp Version project và beta từ main/master. `README.md:187`. | `.github/scripts/test_release_version.py`, `ReleaseDocumentationTests` đối chiếu ref tài liệu với hàm cấp release identity. |

## Quyết định triển khai

- ABI tăng từ 2.3 lên 2.4 vì thêm hai export chat. Host yêu cầu ít nhất 2.4, nên cần phân phối host và DLL cùng bản build. Căn cứ ở `Interop/NativeAbi.cs:16` và `rust/crates/vnotch-ffi/src/abi.rs:259`.
- Khi hàng settings đầy, lời gọi SaveAsync chờ slot trước khi trả về. Cách này giới hạn snapshot trong hàng và giữ semantics snapshot trước khi caller tiếp tục, với đánh đổi caller có thể bị chặn khi đĩa chậm.
- Dedup file đọc thêm một lượt streaming trên snapshot đã lưu để hash đúng byte thực tế, kể cả khi nguồn thay đổi trong lúc import. Bộ đệm 64 KiB dùng lại helper hiện hữu.
- Phiên bản notes lấy từ project hiện tại, stable 2.6.0 và mẫu beta 2.6.0-beta.1.1.

## Kết quả kiểm chứng

| Kiểm tra | Lệnh và kết quả thật | Log |
|---|---|---|
| Build managed Release | `dotnet build V-Notch.sln -c Release --no-restore -warnaserror` đạt 0 warning, 0 error, 31,36 giây. Restore locked đã đạt trên clone baseline. | `managed-final3.log` |
| Build native Release | `cargo build --manifest-path rust/Cargo.toml --release --locked -p vnotch-ffi -p vnotch-uninstall` đạt, 7 phút 10 giây. | `native-release-final.log` |
| Rust hồi quy cuối | `cargo test --manifest-path rust/Cargo.toml --locked -p vnotch-core -p vnotch-ffi -p vnotch-uninstall --tests` đạt **1.002/1.002**, gồm 586 Core, 410 FFI unit, 3 native_download và 3 uninstaller. | `rust-tests-final3.log` |
| Clippy và rustfmt | `cargo clippy --manifest-path rust/Cargo.toml --workspace --all-targets --locked -- -D warnings` và `cargo fmt --manifest-path rust/Cargo.toml --all -- --check` đạt. Ba lỗi độ dài hàm/số tham số của bản vá đầu đã được xử lý trước lượt Clippy cuối. | `clippy-final2.log` |
| C# whitespace | `dotnet format whitespace V-Notch.sln --verify-no-changes --no-restore --include <18 file C# thay đổi>` trả 0. | `format-changed-final.log` |
| xUnit tập hồi quy đầu | `dotnet test ... --filter <các lớp liên quan 15 ID>` đạt 57/57 với native debug. Sau đó bỏ một test Gemini trùng nội dung với test bao quát hơn. | `regression.log`, `results/regression.trx` |
| xUnit bộ rộng | `dotnet test Tests/VNotch.Tests.csproj -c Release --no-build --no-restore --filter 'Category!=DesktopIntegration&Category!=Performance&Category!=ArchitectureScale'` chạy **3.952 ca, 3.951 đạt, 1 thất bại, 0 skip**, 15 phút 27 giây. Lượt này dùng DLL Rust debug, và ca scrubber 20 MiB dense vượt budget 1 giây với 1.333,05 ms. | `all-headless.log`, `results/all-headless.trx` |
| xUnit hồi quy với DLL Release | Chép output test sang thư mục tạm riêng, thay bằng DLL Rust Release vừa build, chạy `dotnet vstest ... /TestCaseFilter:<các lớp hồi quy, ScrubberPerformanceTests và ArchitectureScaleTests>`. **61/61 đạt**, 24,90 giây. Cả ca scrubber từng đỏ và bộ lưu trữ 100/1.000 mục đều đạt. Scrubber dense 68,13 ms, sparse 44,36 ms. | `release-regression.log`, `results/release-regression.trx` |
| xUnit tích hợp HEAD cuối | Build project test sau khi nhận commit đồng thời đạt 0 warning, 0 error. Chạy lại các lớp hồi quy, hiệu năng, release-feed và ABI handshake với DLL Rust Release đạt **73/73**, 0 skip, 19 giây. Filter loại DesktopIntegration. | `managed-integrated.log`, `integrated-regression.log`, `results/integrated-regression.trx` |
| Pipeline Python | `python -X utf8 -B -m unittest discover -s .github/scripts -p 'test_*.py'` đạt 28/28. Dòng CodeQL diagnostic trong output thuộc fixture kiểm parser diagnostic của pipeline. | `pipeline-final3.log` |
| Locale | `python -B Tools/validate_locales.py` đạt cho 16 locale so với tiếng Anh, 1.295 khóa/locale. | `locale.log` |
| Cargo audit | `cargo audit --file rust/Cargo.lock --db <advisories> --json` trả 0, **0 vulnerabilities, 0 warnings**. Lặp trên lockfile của bản xuất sạch với cùng DB cũng đạt. | `audit-final.json`, `audit-clean.json` |
| Lite runtime | `Build-TranslationRuntime.ps1` đã thử trên clone, dừng do thiếu `Microsoft Visual Studio/Installer/vswhere.exe`. | `lite.log` |
| Git và notes | `git diff --check` đạt. So sánh Git content của 40 đường dẫn với tree xuất trả 0, gồm 38 đường dẫn sửa review và 2 đường dẫn của commit đồng thời. Index repo gốc rỗng. Notes stable và beta được tạo từ bản xuất sạch. | `candidate-tree.txt`, `candidate-path.txt` |

Bộ xUnit rộng chưa được chạy lại toàn bộ với DLL Release. Lượt Release chạy lại các lớp hồi quy và ca thời gian từng thất bại, sau đó lượt tích hợp 73 ca kiểm thêm phần release-feed và ABI trên HEAD cuối. Kết quả này xác nhận 15 bản sửa qua những test nêu trên, cùng các giới hạn ở cuối báo cáo.


## Cây nguồn sạch và release notes

Cây nguồn được xuất bằng `git write-tree` và `git checkout-index` trong clone tạm, với mã `f90095b703f02c9a52517fbed1e03f6556695bda`. Bản xuất ở `C:\Users\w00t\AppData\Local\Temp\vnotch-fix-1796869684621\clean-f90095b703f0`. Kiểm tra `git --work-tree=<bản xuất> diff --quiet f90095b703f02c9a52517fbed1e03f6556695bda --` trả mã 0. Repo gốc bắt đầu sạch tại HEAD nêu trên. Bản xuất chứa tập tệp nguồn Git và bản sửa, tách khỏi output build.

Hai lệnh `python -B .github/scripts/release_version.py --notes 2.6.0` và `--notes 2.6.0-beta.1.1` chạy ngay trong bản xuất đều trả mã 0, mỗi phần nội dung có 1.310 ký tự sau trim. Kết quả được lưu ở `docs/review/RELEASE-NOTES-2.6.0.md` và `docs/review/RELEASE-NOTES-2.6.0-beta.1.1.md`.

Log và TRX của phiên nằm ở `C:\Users\w00t\AppData\Local\Temp\vnotch-fix-1796869684621`. `audit-final.json` ghi cơ sở RustSec SHA `94bf588e60c2b4779286058de56a44d65725d6ec`, cập nhật 09/12/2026, 1.630 advisory và 312 dependency. `audit-clean.json` lặp kiểm tra bằng cùng DB trên lockfile của bản xuất và cũng trả 0 lỗi, 0 cảnh báo.

## Giới hạn còn lại

- Máy thiếu Visual Studio C++ Build Tools và vswhere. Lệnh Build-TranslationRuntime.ps1 dừng tại dòng 57. Wiring stage và kiểm sáu DLL đã có test, còn build C++/CTest và installer chứa DLL thật cần runner có toolchain.
- DesktopIntegration có bước chuẩn bị audio chỉ cho runner GitHub Windows dùng một lần ở `Tools/Initialize-DesktopTestRunner.ps1:7`. Phiên này dùng test chạy nền và dữ liệu tạm riêng.
- Kiểm tra định dạng C# trong đợt sửa áp dụng cho các file thay đổi. Báo cáo review ban đầu ghi nhận chẩn đoán định dạng tồn tại ở những phần khác của solution.
- Các báo cáo và notes ở docs/review thuộc thư mục bị Git ignore. CHANGELOG.md đã có ngoại lệ ignore để được đưa vào cây nguồn của lần commit tiếp theo.
