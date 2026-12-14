# Chính Sách Ký Số Mã Nguồn - V-Notch

**Ngày hiệu lực:** 14 tháng 12 năm 2026

**Nhà phát triển / Duy trì:** w0otdev & viper1aa  
**Mã nguồn:** [github.com/w0otdev/V-Notch](https://github.com/w0otdev/V-Notch)  
**Liên hệ:** [github.com/w0otdev/V-Notch/issues](https://github.com/w0otdev/V-Notch/issues)  
**Bản tiếng Anh:** [CODE_SIGNING_POLICY.md](CODE_SIGNING_POLICY.md)  

> Free code signing provided by [SignPath.io](https://signpath.io), certificate by [SignPath Foundation](https://signpath.org).  
> *(Dịch vụ ký số mã nguồn miễn phí được cung cấp bởi SignPath.io, chứng chỉ do SignPath Foundation cấp.)*

---

## 1. Mục đích và Quản lý Chứng chỉ

Các bản dựng phát hành chính thức trên Windows và trình cài đặt của V-Notch được ký Authenticode bằng chứng chỉ ký số X.509 cấp cho **SignPath Foundation** (`CN=SignPath Foundation, O=SignPath Foundation, C=US, S=DE, L=Lewes`).

Khóa bí mật (private key) được tạo và lưu giữ độc quyền bên trong Mô-đun Bảo mật Phần cứng (HSM) của SignPath. Nhóm phát triển dự án không có quyền truy cập vào khóa bí mật này; không có tệp PFX hay khóa ký số nào được lưu trên máy cá nhân của lập trình viên hoặc trong kho mã nguồn này.

---

## 2. Vai trò Nhóm và Kiểm soát Truy cập

| Vai trò | Phụ trách | Trách nhiệm |
| --- | --- | --- |
| **Committers & Reviewers** | `w0otdev` (Phuoc Le Huynh Tan), `viper1aa` | Duy trì mã nguồn, rà soát pull request từ cộng đồng, và hợp nhất thay đổi vào nhánh phát hành. |
| **Approvers** | `w0otdev` (Phuoc Le Huynh Tan) | Kiểm tra và phê duyệt thủ công từng yêu cầu ký bản phát hành trên SignPath theo chính sách `release-signing` (yêu cầu `1` lượt duyệt). |
| **Submitters (Hệ thống build tự động)** | GitHub Actions ([`Release Installer`](../.github/workflows/release.yml)) | Đóng gói bản dựng chính thức trên runner Windows của GitHub và gửi yêu cầu ký qua tích hợp hệ thống build tin cậy `GitHub.com` của SignPath. |

- **Rà soát mã nguồn:** Mọi đóng góp từ bên ngoài đều phải được người duy trì dự án kiểm tra và phê duyệt trước khi hợp nhất vào nhánh `main` hoặc `master`.
- **Bảo mật tài khoản:** Các thành viên giữ vai trò duy trì và phê duyệt bảo vệ tài khoản GitHub và SignPath bằng xác thực đa yếu tố (MFA).

---

## 3. Nguồn gốc Bản dựng và Phạm vi Ký số

Các bản phát hành chính thức chỉ được dựng trực tiếp từ các commit công khai trên kho lưu trữ `https://github.com/w0otdev/V-Notch.git` bằng runner Windows của GitHub. Quy trình đóng gói phát hành tự động chỉ chạy sau khi bộ kiểm tra `CI` đạt trên nhánh `main`, `master`, hoặc tag ổn định `v<Version>` khớp với `V-Notch.csproj`.

Trước khi ký, SignPath thực hiện xác minh đồng thời hệ thống build tin cậy (`GitHub.com`) và chính sách nguồn gốc (origin policy) đối với kho mã nguồn này.

### Các tệp được ký

| Tệp thực thi / Thư viện | Slug cấu hình | Mục đích |
| --- | --- | --- |
| `V-Notch.exe` | [`initial`](../scripts/SignPath-Payload.xml) | Ứng dụng desktop V-Notch chính trên Windows |
| `vnotch_rust.dll` | [`initial`](../scripts/SignPath-Payload.xml) | Thư viện runtime Rust native |
| `uninstall.exe` | [`initial`](../scripts/SignPath-Payload.xml) | Trình gỡ cài đặt ứng dụng |
| `translation/VNotch.Translation.dll` | [`initial`](../scripts/SignPath-Payload.xml) | Thư viện cầu nối native cho dịch cục bộ |
| `extract-payload.exe` | [`extractor`](../scripts/SignPath-Extractor.xml) | Mô-đun giải nén 7-Zip SFX (khi có sẵn trên runner GitHub) |
| `V-Notch-Setup.exe`, `V-Notch-Setup-SelfContained.exe` | [`installer`](../scripts/SignPath-Installer.xml) | Trình cài đặt NSIS phát hành chính thức (bản cần .NET và bản đóng gói sẵn) |

- **Xác minh sau ký và Toàn vẹn cập nhật:** Trước khi công bố, workflow chạy [`scripts/Assert-SignPathArtifacts.ps1`](../scripts/Assert-SignPathArtifacts.ps1) để xác nhận chữ ký Authenticode hợp lệ, có dấu thời gian (timestamp) và trùng khớp thumbprint chứng chỉ trên toàn bộ tệp đóng gói lẫn trình cài đặt; đồng thời tạo mã băm SHA-256 và ký riêng manifest cập nhật bằng ECDSA P-256 trong môi trường được bảo vệ `update-signing`.
- **Tách biệt bản ký thử nghiệm:** Chính sách `test-signing` sử dụng chứng chỉ tự ký không tin cậy chỉ để kiểm thử quy trình CI/CD trên runner của GitHub. Các tệp ký thử nghiệm không bao giờ đi vào bước ký manifest cập nhật hay phát hành công khai trên GitHub Releases.

---

## 4. Quyền riêng tư và Xử lý Dữ liệu

V-Notch ưu tiên xử lý cục bộ trên thiết bị: ứng dụng không chứa telemetry, không analytics, không quảng cáo, không mã định danh theo dõi người dùng, không yêu cầu tài khoản V-Notch và không vận hành máy chủ backend riêng.

Các kết nối mạng ra ngoài chỉ phát sinh cho những tính năng chức năng hoặc tùy chọn (opt-in) được nêu rõ (như kiểm tra cập nhật và toàn vẹn bản phát hành trên GitHub, tra cứu ảnh bìa và lời bài hát, dự báo thời tiết tùy chọn, tải mô hình dịch cục bộ tùy chọn từ Hugging Face, quy đổi tiền tệ trong Spotlight, hoặc nhà cung cấp AI do người dùng tự cấu hình). Chi tiết về lưu trữ cục bộ, mã hóa và điểm đến mạng được trình bày đầy đủ trong [Chính sách Bảo mật](PRIVACY_POLICY_VI.md) ([English](PRIVACY_POLICY.md)) và [Điều khoản Dịch vụ](TERMS_OF_SERVICE_VI.md) ([English](TERMS_OF_SERVICE.md)).

---

## 5. Xác minh Bản phát hành Chính thức và Báo cáo Sự cố

- Các bản phát hành có chữ ký chính thức chỉ được công bố tại [GitHub Releases](https://github.com/w0otdev/V-Notch/releases).
- Người dùng có thể kiểm tra chữ ký Authenticode trong Windows (**Properties → Digital Signatures**, người ký: `SignPath Foundation`) và đối chiếu mã băm SHA-256 với tệp `checksums.txt` đi kèm.
- Mọi nghi ngờ về can thiệp tệp, lỗ hổng bảo mật hoặc vi phạm chính sách xin báo qua [GitHub Issues](https://github.com/w0otdev/V-Notch/issues), hoặc gửi trực tiếp tới SignPath qua địa chỉ `support@signpath.io`.
