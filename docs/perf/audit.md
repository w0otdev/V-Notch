# Audit hiệu năng — dừng tại đo nền

Commit nền: d49bf8eab6dcd0e6b1e65b88b6397c5ff5324b6d; nhánh perf/overnight-audit.

**Chưa hoàn thành bước audit/profiling.** Lệnh test nền thất bại ở khâu biên dịch. Theo yêu cầu dừng toàn bộ khi nền đỏ, không chạy benchmark, không thử tối ưu và không sửa lỗi nền ngoài phạm vi. [baseline.md](baseline.md) ghi đầy đủ thời gian và lỗi.

## Ưu tiên xử lý trước khi tiếp tục

Các mục dưới đây là blocker đã quan sát, không phải bảng xếp hạng hotspot đã đo. Chưa có dữ liệu để tính tác động hiệu năng/rủi ro cho một thay đổi sản phẩm.

| Ưu tiên | Bằng chứng | Tác động và rủi ro | Đề xuất, chưa áp dụng |
| --- | --- | --- | --- |
| P0 | Tests/MainWindowAnimationHelperTests.cs:107, xUnit2012; build exit 1 và test exit 1 | Chặn build solution/test trước khi chạy case; chưa thể chứng minh bảo toàn hành vi | Sửa riêng assertion theo analyzer, giữ nguyên điều kiện kiểm tra, rồi thiết lập lại baseline trong lượt công việc mới |
| P0 | Clippy --workspace --all-targets exit 101; vnotch-core lib có 10 lỗi, lib test có 15 lỗi theo compiler | Không thể đạt cổng lint hiện hành; các tổng này có lỗi trùng nhau, không cộng thành 25 lỗi độc lập | Xử lý lint trong thay đổi riêng, không tắt rule để thông qua |
| P1 | cargo fmt --all -- --check exit 1, nhiều file có khác biệt trước khi sửa | Formatting toàn repo sẽ làm diff lớn, ngoài phạm vi tối ưu | Dọn format riêng, sau đó đo lại |
| P1 | rust/crates/vnotch-ffi/src/sys/m04/hooks.rs:1088 và Tests/MigrationBaseline/M04_PlatformShellBaselineTests.cs:982 có test tạo/ghi/xóa khóa HKCU | Chạy toàn bộ suite trực tiếp gây tác dụng phụ ngoài repo, trái hàng rào hiện tại | Dùng máy/VM dành riêng cho test và phạm vi cho phép rõ ràng ở lượt tiếp theo; không âm thầm bỏ test rồi báo full suite xanh |
| P1 | Tools/MemoryProbe/Program.cs khởi tạo service container/MainWindow từ cấu hình người dùng | Có thể bật network/service thật; không đủ điều kiện đo startup/RAM an toàn trong yêu cầu này | Chuẩn bị môi trường đo cô lập, dữ liệu giả và chặn mạng trước khi chạy |

Ví dụ lỗi Clippy trong log nền: too_many_arguments/too_many_lines ở imaging/artwork.rs:571, :631; assigning_clones ở lyrics/provider_scrapers.rs:182; doc_markdown ở translation/custom_manifest.rs:15; cast_precision_loss trong test imaging/smartcrop/policy.rs:668, :671. Cảnh báo assigning_clones chưa được benchmark nên không được xem là cơ hội tối ưu đã chứng minh >5%.

## Phạm vi chưa được kết luận

| Nhóm yêu cầu | Trạng thái |
| --- | --- |
| CPU, thuật toán, clone, chuyển đổi chuỗi | Chưa profile/benchmark; không kết luận hotspot |
| Allocation, retention, leak, RAM | Chưa đo |
| I/O, async, batching/cache | Chưa đo |
| Contention, công việc trên UI thread | Chưa đo |
| Render/model update và callback/binding | Chưa đo |
| Dependency/features và release profile | Đã đọc manifest để chọn lệnh nền; chưa đo tác động của tùy chọn thay thế |

Release Rust hiện dùng opt-level=3, thin LTO, codegen-units=1, strip=symbols và panic=unwind để phục vụ catch_unwind ở FFI. Không đổi các giá trị này và không khẳng định profile khác sẽ nhanh hơn. Cần nền xanh và số đo trước khi xem xét.

## Trình tự tiếp tục được đề xuất

1. Xử lý blocker build/test/lint trong phạm vi riêng; không sửa kỳ vọng test để che regression.
2. Chạy lại đo nền trên cùng commit, cùng cấu hình và môi trường cô lập phù hợp.
3. Chạy Criterion có sẵn, profile workload liên quan, rồi mới xếp hạng theo tác động/rủi ro.
4. Chỉ giữ bản vá tối thiểu đạt ngưỡng đã yêu cầu và tất cả cổng kiểm chứng cần thiết đều xanh.

Không có thay đổi sản phẩm được giữ hoặc revert trong lượt này.
