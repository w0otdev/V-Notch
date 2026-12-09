# Audit hiệu năng — 09/12/2026

Nhánh `perf/overnight-audit`, từ `development` tại `d49bf8ea`. Ưu tiên đầu tiên là sửa nền đỏ theo yêu cầu bổ sung. Chưa giữ bản vá tối ưu nào trước baseline xanh và benchmark trước/sau.

| Ưu tiên | Bằng chứng trong code | Tác động / rủi ro | Quyết định |
| --- | --- | --- | --- |
| 1 | `foundation/catalog_match.rs::lyrics_normalize_for_matching` tạo stripped, filtered, result và chạy NFD cho cả ASCII; gọi lặp trong chấm điểm ứng viên lyrics | CPU + allocation / thấp nếu giữ nguyên nhánh Unicode | Đo M10 trước; chỉ giữ khi >5% |
| 2 | `imaging/artwork.rs` quét ba loại tương phản, xét tối đa 8⁴ tổ hợp ColorBoundary | CPU / cao vì heuristic ảnh | Thử sửa false positive letterbox qua unit nhưng làm hỏng 3 fixture ảnh thật thu nhỏ; đã bỏ khi chốt, lỗi gốc còn lại |
| 3 | `i18n/mod.rs::keys_for_language` nạp và sắp lại bảng dưới read lock; `get_with` dùng bảng đã cache | CPU, lock / vừa; keys không phải thao tác nhãn thường xuyên | Không thêm cache khi chưa có đường gọi nóng |
| 4 | `sys/m09/engine.rs::collect_immediate_results` giữ read lock qua chấm điểm app/preferences/history; clone app index chỉ là Arc | Đồng thời / vừa-cao | Cần tải đồng thời trước khi đổi lock/ownership |
| 5 | `ArchitectureScaleTests` đo paging chat và clipboard ở 100/1000 bản ghi; allocation được kiểm tra theo trang | I/O, RAM / đổi storage rủi ro cao | Dùng số đo scale; giữ định dạng dữ liệu |
| 6 | Release đã dùng opt-level=3, thin LTO, codegen-units=1, strip=symbols; rebuild native ~6 phút | Build time / đổi profile ảnh hưởng runtime và FFI unwind | Giữ profile/dependency/features hiện tại |
| 7 | Pulse timer dừng khi ẩn/collapse; blur wave clip drawing theo snapshot | UI / phải giữ hình ảnh và animation | Sửa lỗi clip khi resize với pixel test; chưa giảm tần suất tùy tiện |

Clippy perf toàn workspace/all-targets đã xanh, kể cả kiểm tra cuối sau rollback ảnh (23,94 s). Các mục phân tích tĩnh là ứng viên, chưa phải bottleneck runtime được profile. Người dùng yêu cầu chốt trước khi đạt toàn bộ nền xanh; không có tối ưu sản phẩm được giữ. Criterion chỉ được biên dịch dở, chưa có bộ số đo trước/sau; không khẳng định các ứng viên trên sẽ cải thiện >5%.

## Cập nhật sửa nền

Đã sửa false crop và giữ 52 fixture ảnh/crop; raw-mouse worker nay dùng desktop của luồng gọi, 65 hồi quy UI qua và toàn bộ Rust 998/998 xanh. Người dùng yêu cầu push trước full C#/coverage cuối. Không có tối ưu runtime được giữ bằng số đo >5%; trạng thái hiện tại ở [REPORT.md](REPORT.md).
