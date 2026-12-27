# Nhật ký hiệu năng

2026-12-12 17:04:30 +07:00 — bắt đầu, hạn 19:04:30. Nhánh perf/overnight-loop từ development cd402de8.
Đầu vào có thay đổi cục bộ tại Tests/{AccentThemeTests,MainWindowModulePresentationTests}.cs và Windows/{MainWindow.LiquidGlass.cs,MainWindow.xaml,SettingsWindow.Accent.cs,SettingsWindow.xaml}.
Kiểm tra nền theo .github/workflows/ci.yml. Build Release Rust và .NET đều đạt. Clippy báo hai lỗi và rustfmt phát hiện ba chỗ lệch định dạng.

17:07 UTC+7 — vnotch-core đạt 530/531. Chạy lại riêng idle_options_survive_reload_and_follow_the_selected_mode vẫn lỗi tại settings/model.rs:1487. Trong lúc kiểm tra, HEAD chuyển sang 822fb4a0, gồm sáu tệp kể trên.

17:11:52 UTC+7 — đã nhận kết quả Rust Release cuối cùng. Dừng theo điều kiện 3 trước vòng 1. Chưa đo baseline, thử giả thuyết, commit hoặc revert. Đề xuất cần duyệt và lệnh tái hiện nằm trong [báo cáo ngày 12/12](REPORT.md).

17:37:40 UTC+7 — người dùng yêu cầu sửa lỗi nền, tiếp tục tối ưu, gộp nhánh con và theo dõi CI. Giữ hạn tối ưu 19:04:30. Hai lượt CI của development tại cd402de8 đều lỗi bước Rust. dev-features và release/release-2.6.1 đã có trong development. Nhánh backup cục bộ không có tổ tiên chung với development.

18:45:19 UTC+7 — vòng 1. 1.087 test Rust, lint và build đạt. Nhóm 55 ca hồi quy WPF đã qua sau khi khắc phục 10 lỗi của lượt đầu. Cargo đã dùng opt-level 3, thin LTO, một codegen unit, strip và unwind theo hợp đồng FFI. Đo ABI trên 17 locale cho thấy lần tìm đầu tốn 188,34 ± 14,00 ms so với 7,25 ms cho cả 1.016 lượt sau đó. Giả thuyết duy nhất là lưu tạm dạng chữ thường Unicode theo mã chuỗi trong khi dựng chỉ mục để tránh lặp chuyển chữ cho từng cặp lúc gộp. Đối chiếu thứ tự kết quả bằng SHA-256 trên 20.315 truy vấn.

19:01:33 UTC+7 — hoàn tác vòng 1 sau 16 phút 14 giây, vượt trần 15 phút. Bản thử giảm lần tìm đầu từ 188,34 ± 14,00 ms xuống 34,52 ± 0,79 ms nhưng lô truy vấn nóng từ 7,249 ± 0,238 lên 7,604 ± 0,768 ms. Cùng SHA-256 trên 20.315 kết quả, 1.088 test Rust đạt. Đảo đúng diff chưa commit, lưu bản vá thử trong artifacts cục bộ. Còn dưới 15 phút nên dừng các vòng. Chuyển sang kiểm chứng bản đã khôi phục và thực hiện yêu cầu merge, push development, theo dõi CI.

19:33 UTC+7 — ngoài vòng tối ưu, đã build lại hai DLL sau khi hoàn tác. Kiểm tra Rust, pipeline, export đạt. Sửa liên kết độ mờ pin sau lượt .NET 4.111/4.112. Nhóm pin 15/15 và Performance cùng ArchitectureScale 18/18 đạt.
