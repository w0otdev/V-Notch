# Chính Sách Bảo Mật - V-Notch

**Ngày hiệu lực:** 31 tháng 10 năm 2026

**Bản công bố trước:** 24 tháng 10 năm 2026

**Phạm vi:** Bản thảo cập nhật ngày 12 tháng 12 năm 2026 dựa trên mã nguồn v2.7.0 đang phát triển. Tính năng tùy thuộc vào bản đã cài.

**Nhà phát triển:** w0otdev & viper1aa  
**Liên hệ:** [github.com/w0otdev/V-Notch/issues](https://github.com/w0otdev/V-Notch/issues)  

---

## 1. Giới thiệu

V-Notch là ứng dụng desktop miễn phí, mã nguồn mở dành cho Windows, tái hiện trải nghiệm notch kiểu macOS và Dynamic Island của iPhone. Ứng dụng hiển thị phương tiện đang phát, trạng thái pin và Bluetooth, khay chứa tệp tạm thời (File Shelf), xem trước camera, âm lượng hệ thống và bộ trộn âm thanh từng ứng dụng, màn hình theo dõi tài nguyên phần cứng (CPU, RAM, GPU), đồng hồ, lịch, bộ đếm giờ/bấm giờ, trình tìm kiếm và khởi chạy nhanh Spotlight, cùng các thông tin ngữ cảnh khác với hoạt ảnh mượt mà và hiệu ứng quang học kính lỏng (Liquid Glass).

Chính sách bảo mật này giải thích chi tiết dữ liệu nào ứng dụng truy cập, tại sao truy cập, dữ liệu đó đi đâu, và được lưu giữ trong bao lâu. Nội dung phản ánh hành vi thực tế của mã nguồn được công khai tại [github.com/w0otdev/V-Notch](https://github.com/w0otdev/V-Notch).

**Nguyên tắc cốt lõi:** V-Notch ưu tiên xử lý cục bộ trên thiết bị của bạn. Ứng dụng không có analytics, không telemetry, không quảng cáo, không theo dõi định danh người dùng, và không yêu cầu tài khoản V-Notch. Ứng dụng không vận hành bất kỳ máy chủ backend riêng nào. Các yêu cầu mạng ra ngoài chỉ phục vụ các mục đích chức năng hoặc tùy chọn cụ thể: kiểm tra cập nhật và xác minh mã băm bản phát hành, lấy ảnh bìa, lời bài hát, phụ đề hoặc Spotify Canvas cho bài hát bạn đang phát, quy đổi tỷ giá tiền tệ trong máy tính Spotlight, tải mô hình dịch cục bộ tùy chọn từ Hugging Face, và (nếu bạn chủ động bật) hiển thị dự báo thời tiết. Spotlight AI tùy chọn gửi tin nhắn và ngữ cảnh hội thoại tới nhà cung cấp bạn chọn, đồng thời có thể tra cứu số dư DeepSeek khi bạn yêu cầu. Control Center có thể đo độ trễ khi mở menu Mạng và tra cứu IP công khai theo yêu cầu (§4.10). Tất cả kết nối mạng được mô tả chi tiết trong Mục 4.

Chính sách bảo mật này cần được đọc cùng với [Điều Khoản Dịch Vụ](TERMS_OF_SERVICE_VI.md) của chúng tôi, văn bản điều chỉnh việc sử dụng ứng dụng nói chung, bao gồm các tuyên bố miễn trừ trách nhiệm, giới hạn trách nhiệm pháp lý, và luật áp dụng cùng quy trình giải quyết tranh chấp áp dụng cho cả hai văn bản này.

Tài liệu này mô tả hoạt động của chính ứng dụng, không cam kết rằng trang web độc lập, thành phần hệ điều hành, WebView, CDN hoặc các bản dựng do người khác sửa đổi không xử lý dữ liệu. Cần đối chiếu tính năng và hành vi với bản cài đặt thực tế.

Chính sách này dùng các thuật ngữ sau:
- **"Cục bộ"**: dữ liệu ở lại trên máy của bạn và không được V-Notch chủ đích gửi tới nhà cung cấp ngoài, trừ ngoại lệ nêu rõ.
- **"Tạm thời"**: dữ liệu chỉ giữ trong bộ nhớ (RAM/VRAM) trong khi cần để hiển thị hoặc xử lý, sau đó bị loại bỏ ngay lập tức; không bao giờ ghi xuống đĩa.
- **"Tùy chọn (opt-in)"**: tính năng ở trạng thái tắt và không hoạt động cho đến khi bạn chủ động bật hoặc kích hoạt nó.

---

## 2. Tổng quan nhanh

| Khả năng | Truy cập gì | Rời khỏi thiết bị? | Lưu trữ trên đĩa? |
|---|---|---|---|
| **Phương tiện đang phát** | Tên bài, nghệ sĩ, album, ảnh bìa, vị trí phát, trạng thái (Windows SMTC) | Không (trừ tra cứu ảnh bìa/lời/phụ đề, xem §4) | Không (tạm thời trong bộ nhớ) |
| **Tra cứu ảnh bìa album** | Tên bài + nghệ sĩ gửi đi như một truy vấn tìm kiếm | Có: YouTube/Google (`/results`, `/oembed`, `/youtube/v3/search`, `/youtube/v3/videos`), SoundCloud (`soundcloud.com`, `m.soundcloud.com`), Piped/Invidious | Có: ánh xạ nguồn có thể lưu cục bộ (§5.3); ảnh có thể được cache bởi thành phần hiển thị |
| **Lời bài hát đồng bộ** | Tên bài, nghệ sĩ, album, thời lượng và mã bài hát hoặc video nếu có | Có, nhiều nguồn có thể nhận cùng truy vấn (§4.3) | Bộ nhớ đệm trong RAM |
| **Control Center** | Thông tin mạng, màn hình, thiết bị Bluetooth và mức pin | Đo độ trễ, tra cứu IP công khai và dịch vụ DNS đã chọn (§4.10) | Tùy chọn ứng dụng và cấu hình Windows có thể được lưu. Kết quả sao chép có thể vào lịch sử clipboard. |
| **Phụ đề YouTube / Captions** | Video ID + yêu cầu track phụ đề qua Android Innertube player (`com.google.android.youtube`) | Có: YouTube (`youtube.com/youtubei/v1/player`, `youtube.com/api/timedtext`) | Không (tạm thời trong bộ nhớ) |
| **Spotify Canvas (tùy chọn)** | Phiên Spotify web (`sp_dc`), tên bài + nghệ sĩ | Có: Spotify, Musixmatch (dự phòng) | Phiên được mã hóa cục bộ bằng Windows DPAPI |
| **Thời tiết (opt-in)** | Vị trí gần đúng dựa trên IP (`ipwho.is`) hoặc tên thành phố thủ công | Có: `ipwho.is`, Open-Meteo | Không (tạm thời trong bộ nhớ) |
| **Kiểm tra, tải cập nhật & xác minh toàn vẹn** | Header HTTP tiêu chuẩn (`V-Notch-Updater`, `V-Notch-Integrity-Checker`) | Có: GitHub Releases API, Atom feed & máy chủ asset bản phát hành | Thông tin phiên bản trong bộ nhớ; bộ cài tải vào thư mục tạm khi cập nhật |
| **Spotlight AI (tùy chọn)** | Tin nhắn gửi, ngữ cảnh gần đây, khóa API, model | Có: nhà cung cấp AI được chọn (§4.8) | Khóa và lịch sử chat mã hóa cục bộ (§5.6) |
| **Dịch trực tiếp và tóm tắt (tùy chọn)** | Văn bản được chọn qua UI Automation; clipboard chỉ khi bạn yêu cầu | Không gửi văn bản; tải model tùy chọn kết nối `huggingface.co` (`*.huggingface.co`, `*.hf.co`) | Chỉ model/cấu hình (xác minh SHA-256 cục bộ); cache bản dịch nằm trong RAM |
| **Tìm kiếm & Launcher Spotlight** | Tên ứng dụng cục bộ, metadata tệp cục bộ (bộ lập chỉ mục tích hợp / Windows Search / Everything), biểu thức toán & tiền tệ | Không với tìm kiếm/toán cục bộ; quy đổi tiền tệ truy vấn `api.frankfurter.dev` khi trực tuyến (§4.6) | Lịch sử tần suất khởi chạy lưu cục bộ (tối đa 100 mục, xem §5) |
| **Chụp nền hiệu ứng Liquid Glass** | Pixel màn hình ngay dưới vùng notch (DXGI / Magnification API) | Không | Không (xử lý theo từng frame trên GPU/CPU và giải phóng ngay) |
| **Giám sát phần cứng hệ thống** | Tỷ lệ dùng CPU, mức RAM, tải GPU (Windows performance counters / DXGI) | Không | Không (tạm thời trong bộ nhớ) |
| **Xem trước camera (opt-in)** | Khung hình camera trực tiếp | Không | Không (không bao giờ ghi lại, chụp hay lưu) |
| **File Shelf** | Đường dẫn tệp + metadata tệp cơ bản (tên, kích thước, loại) | Không | Đường dẫn lưu cục bộ trong cài đặt (xem §5) |
| **Âm lượng & Audio Mixer** | Đọc/điều chỉnh âm lượng tổng và từng ứng dụng (Core Audio) | Không | Không |
| **Phát hiện nguồn phát** | Tiêu đề cửa sổ đang hiển thị; URL trình duyệt (UI Automation) | Không | Có thể: ánh xạ tiêu đề media/nguồn trong cache (§5.3); nhật ký chẩn đoán và lỗi nếu bật (§5.4) |
| **Nhật ký chẩn đoán & báo cáo lỗi** | Sự kiện kỹ thuật, lỗi, chi tiết ngoại lệ chưa xử lý (chỉ khi `EnableDiagnosticLogging` đang bật) | Không | Có: `vnotch-debug.log` và `vnotch-crash.log` (kèm bản xoay vòng `.old`, xem §5.4) |
| **Bluetooth & trạng thái pin** | Tên thiết bị, loại, mức pin phụ kiện, trạng thái kết nối | Không | Không (tạm thời trong bộ nhớ) |
| **Lịch sử, Chỉ báo & Xem trước Clipboard** | Văn bản, HTML/RTF, ảnh, tệp/thư mục đã sao chép và metadata ứng dụng nguồn | Lịch sử Clipboard không tự động tải nội dung lên | Có: tại `%LOCALAPPDATA%\V-Notch\Clipboard\` (§3.10, §5.7) |
| **Chỉ báo quyền riêng tư** | Micro, camera, hoặc quay màn hình có đang hoạt động không | Không | Không (tạm thời trong bộ nhớ) |
| **Đồng hồ, Lịch, Hẹn giờ & Tiếng ồn trắng** | Giờ hệ thống, bộ đếm ngược, bấm giờ, âm thanh nền tổng hợp | Không | Cấu hình hẹn giờ lưu trong cài đặt |
| **Cử chỉ chuột** | Di chuyển/nhấp chuột trên vùng notch | Không | Không |
| **Cắt ảnh bìa thông minh** | Nhận diện đối tượng YOLOX-Nano trên thiết bị (ONNX Runtime) | Không | Không (chạy 100% cục bộ) |

### Tổng quan dịch vụ mạng và lưu trữ

| Dịch vụ | Mục đích |
| --- | --- |
| GitHub Releases API & Máy chủ Asset (`api.github.com`, `github.com`, `objects.githubusercontent.com`, `release-assets.githubusercontent.com`) | Kiểm tra cập nhật (`V-Notch-Updater`) và xác minh tính toàn vẹn mã băm tệp nhị phân bản phát hành ở chế độ nền (`V-Notch-Integrity-Checker`) |
| Các nguồn và dịch vụ tổng hợp lời bài hát (§4.3) | Tìm lời và mốc thời gian |
| Cổng mạng, `1.1.1.1` và `api.ipify.org` | Đo độ trễ và tra cứu IP công khai (§4.10) |
| YouTube / SoundCloud (`youtube.com`, `googleapis.com`, `soundcloud.com`, `m.soundcloud.com`) | Ảnh thu nhỏ, metadata video (`/youtube/v3/search`, `/youtube/v3/videos`), oEmbed/tìm kiếm SoundCloud, và phụ đề công khai (`com.google.android.youtube`) |
| Spotify Web Services | Canvas thử nghiệm, mặc định tắt; yêu cầu chủ động bật; phiên được mã hóa bằng Windows DPAPI |
| Open-Meteo / ipwho.is | Thời tiết tùy chọn |
| Hugging Face (`huggingface.co`, `*.huggingface.co`, `*.hf.co`) | Tải mô hình dịch cục bộ theo yêu cầu kèm xác minh SHA-256 cục bộ |
| Frankfurter API (`api.frankfurter.dev`) | Tra cứu tỷ giá quy đổi tiền tệ trực tiếp trong máy tính Spotlight |
| OpenAI / Google Gemini / Anthropic Claude / DeepSeek | Tin nhắn và ngữ cảnh hội thoại AI tùy chọn; làm mới số dư DeepSeek khi có yêu cầu |

Cài đặt và một số bộ nhớ đệm cục bộ được lưu tại `%APPDATA%\V-Notch\`. Khi tính năng ghi nhật ký chẩn đoán (`EnableDiagnosticLogging`) được bật, nhật ký chẩn đoán (`vnotch-debug.log`) và báo cáo sự cố cục bộ (`vnotch-crash.log`, kèm các bản xoay vòng `.old`) có thể được ghi tại `%APPDATA%\V-Notch\`, `AppContext.BaseDirectory`, hoặc `%TEMP%\` (xem Mục 5.4). Lịch sử trò chuyện AI đã mã hóa được lưu riêng tại `%LOCALAPPDATA%\V-Notch\spotlight-chats.enc` (đường dẫn cũ `%LOCALAPPDATA%\VNotch\spotlight-chats.enc`). Các bộ nhớ đệm thành phần và tệp tạm khác được mô tả tại Mục 5. Tìm kiếm Spotlight cục bộ không tải truy vấn lên mạng; Spotlight AI chỉ gửi nội dung bạn chủ động gửi tới nhà cung cấp đã chọn.

**Phương tiện bên thứ ba:** Canvas sử dụng các endpoint không chính thức của Spotify và yêu cầu xác nhận trước khi đăng nhập hoặc gửi yêu cầu. Spotify có thể hạn chế quyền truy cập; việc bật tính năng không đồng nghĩa với sự cấp phép từ nền tảng. Phụ đề YouTube phải được truy cập và sử dụng theo điều khoản của YouTube và luật hiện hành. Việc sử dụng hợp lý được đánh giá theo từng trường hợp. Hãy đọc [lưu ý về nền tảng bên ngoài](TERMS_OF_SERVICE_VI.md#4-nền-tảng-và-nội-dung-bên-ngoài) trước khi bật các tính năng này.

> [!NOTE]
> **An toàn khóa API:** Thông tin xác thực API do người dùng cung cấp (OpenAI, Gemini, Claude, DeepSeek, YouTube) được mã hóa cục bộ bằng Windows DPAPI. V-Notch không duy trì máy chủ trung gian. Nhóm phát triển không chịu trách nhiệm về chi phí phát sinh từ bên thứ ba, việc cạn hạn mức, hoặc thông tin xác thực bị lộ từ môi trường người dùng hay các bản dựng thử nghiệm trước phát hành. Vui lòng thiết lập giới hạn chi tiêu trên tài khoản nhà cung cấp của bạn.

Chấm chỉ báo quyền riêng tư sử dụng báo cáo thu hình từ Windows cùng tín hiệu ghi hình cục bộ từ Bandicam, OBS Studio và FFmpeg. Chúng chỉ cung cấp chỉ báo trạng thái và không phát hiện được mọi phương thức ghi hình.

---

## 3. Dữ liệu được truy cập trên thiết bị của bạn

### 3.1 Phương tiện đang phát (Windows Media Session)

V-Notch dùng API System Media Transport Controls (SMTC) của Windows để đọc metadata về phương tiện đang phát trên hệ thống, ví dụ từ Spotify, trình phát web YouTube/SoundCloud, Apple Music, Tidal, hoặc bất kỳ tab trình duyệt nào. Metadata bao gồm tên bài, nghệ sĩ, tên album, ảnh bìa nhúng, vị trí phát, thời lượng, và trạng thái phát/tạm dừng.

Dữ liệu này được đọc liên tục khi đang phát, dùng để hiển thị notch theo thời gian thực, và chỉ giữ trong bộ nhớ. Nó không bao giờ được ghi xuống đĩa. Tên bài và nghệ sĩ có thể được gửi tới các dịch vụ bên thứ ba để tra cứu ảnh bìa, lời bài hát, hoặc phụ đề (xem Mục 4).

### 3.2 Phát hiện nguồn phát (Tiêu đề cửa sổ & URL trình duyệt)

Để xác định *nơi* media đang phát (ví dụ phân biệt tab YouTube với tab SoundCloud) và lấy đúng ảnh bìa cùng lời bài hát, V-Notch thực hiện hai kiểu kiểm tra cục bộ:

- **Quét tiêu đề cửa sổ**: Liệt kê tiêu đề của các cửa sổ cấp cao đang hiển thị và chỉ giữ lại những tiêu đề chứa một trong các từ khóa nền tảng cố định: `spotify`, `youtube`, `soundcloud`, `instagram`, `twitter` / `x`, `apple music`, `apple`, `music`, `twitch`, `discord`, `vesktop`, `netflix`, `tidal`, `deezer`, `bandcamp`, `bilibili`, `vimeo`, `crunchyroll`. Các từ khóa nền tảng mạng xã hội và phát trực tuyến mở rộng dùng để hỗ trợ phát hiện việc phát video/âm thanh bên trong các tab hoặc ứng dụng đó; chúng chỉ được so khớp với văn bản tiêu đề cửa sổ, không đọc nội dung trang. Các tiêu đề cửa sổ không khớp sẽ bị loại bỏ ngay lập tức và không bao giờ được giữ lại.
- **Đọc URL trình duyệt**: Với các trình duyệt được hỗ trợ (Chrome, Edge, Firefox, Brave, Opera, Vivaldi, Zen, Arc, Thorium, Floorp, Waterfox, và các trình duyệt nền Chromium/Gecko khác), ứng dụng dùng API trợ năng UI Automation của Windows để đọc thanh địa chỉ và các tab đang mở nhằm tìm một URL media. Chỉ những URL là liên kết media mới được xử lý.

Việc đọc URL trình duyệt bị chặn cho đến khi cài đặt đã nạp cho phép. Bộ quét đọc quyền từ bộ nhớ, không đọc lại hay theo dõi tệp cài đặt. Tắt **Đọc URL trình duyệt để nhận diện phương tiện** ngăn trả về URL đã cache hoặc kết quả từ lần quét trước đang chạy. Lệnh gọi trợ năng đã bắt đầu có thể hoàn tất, nhưng không có lần đọc mới bắt đầu khi quyền đang tắt. Công tắc này điều khiển việc đọc trợ năng trình duyệt; quét tiêu đề cửa sổ là hoạt động riêng.

Việc kiểm tra này diễn ra hoàn toàn trên thiết bị của bạn. Các tiêu đề và URL được dùng tạm thời để phục vụ phát hiện media và tra cứu ảnh bìa, chỉ được cache ngắn trong bộ nhớ và tệp cache nguồn cục bộ, có thể xuất hiện trong nhật ký chẩn đoán cục bộ khi người dùng bật ghi log (§5.4); ứng dụng không được thiết kế để tải lên tiêu đề cửa sổ thô hoặc URL đầy đủ. Một giá trị suy ra (tên bài và nghệ sĩ) có thể được gửi đi để tra cứu ảnh bìa như mô tả ở Mục 4.

**Lưu ý về tiêu đề cửa sổ nhạy cảm:** Vì tính năng này kiểm tra văn bản tiêu đề của các cửa sổ đang hiển thị có chứa một trong các từ khóa khớp, nó có thể vô tình đọc phải một tiêu đề cửa sổ tiết lộ ngữ cảnh không liên quan đến việc phát media (ví dụ: tiêu đề tab trình duyệt hoặc cửa sổ ứng dụng chứa tên nền tảng khớp như "Discord" hoặc "Instagram" đi kèm với văn bản riêng tư khác). Các tiêu đề không khớp bị loại bỏ ngay lập tức, và các tiêu đề khớp chỉ được dùng tạm thời như mô tả ở trên và không bao giờ được truyền đi dưới dạng văn bản thô. Công tắc **Đọc URL trình duyệt để nhận diện phương tiện** không tắt việc quét tiêu đề này.

### 3.3 Tìm kiếm Spotlight & Trình khởi chạy nhanh (`Alt + Space`)

V-Notch tích hợp trình tìm kiếm Spotlight cho phép bạn tìm ứng dụng, tìm kiếm tệp và tính toán biểu thức toán học hoặc quy đổi tiền tệ:

- **Tìm kiếm ứng dụng**: Lập chỉ mục các phím tắt Start Menu và các ứng dụng Windows đã cài đặt.
- **Tìm kiếm tệp**: Truy vấn bộ lập chỉ mục tệp cục bộ tích hợp, chỉ mục Windows Search Index cục bộ (qua OLE DB) hoặc instance Everything của voidtools đang chạy trên máy (qua Everything IPC socket cục bộ).
- **Máy tính số học & Quy đổi tiền tệ**: Tính toán các biểu thức số học và đại số trực tiếp trên máy bằng bộ tính toán C++ gốc. Khi bạn nhập biểu thức quy đổi tiền tệ (ví dụ `100 USD to VND`) và kết nối mạng được cho phép, V-Notch truy vấn `api.frankfurter.dev` (`https://api.frankfurter.dev/v2/rate/...`) để lấy tỷ giá hối đoái hiện tại (xem §4.6).
- **Bảng xếp hạng tần suất khởi chạy**: Để hiển thị nhanh các mục bạn hay mở, V-Notch lưu một tệp xếp hạng cục bộ (`%APPDATA%\V-Notch\spotlight-usage.json`) chứa ID mục, tên, số lần mở và thời gian gần nhất (giới hạn tối đa 100 mục).

**Spotlight Search xử lý truy vấn ứng dụng/tệp và phép tính toán học cục bộ.** Chế độ AI riêng biệt gửi tin nhắn bạn chủ động gửi và ngữ cảnh hội thoại như mô tả tại §4.8.

### 3.4 Hiệu ứng Liquid Glass & Chụp nền màn hình

V-Notch trang bị động cơ mô phỏng quang học Liquid Glass giúp tái hiện hiện tượng khúc xạ ánh sáng, tán sắc sắc sai (chromatic aberration), uốn mép (edge bend), vát cạnh (bevel) và làm mờ nền theo phong cách macOS và Dynamic Island.

- Để tính toán khúc xạ quang học, V-Notch lấy mẫu một vùng pixel nhỏ của màn hình ngay phía sau notch bằng DirectX 11 (DXGI Desktop Duplication) hoặc Windows Magnification API.
- **Cam kết bảo mật:** Việc lấy mẫu pixel chỉ diễn ra trong bộ nhớ GPU/CPU cục bộ theo từng khung hình để hiển thị hiệu ứng thị giác. Các khung hình bị loại bỏ ngay lập tức sau khi hiển thị lên màn hình. **V-Notch không chủ đích ghi/lưu hoặc tải lên các khung hình được lấy mẫu; Windows và thành phần đồ họa có thể có cơ chế bộ nhớ/cache riêng.**

### 3.5 Giám sát tài nguyên phần cứng (CPU, RAM, GPU)

Module System Monitor đọc các thông số hiệu năng phần cứng theo thời gian thực (tỷ lệ phần trăm sử dụng CPU, dung lượng RAM sử dụng, và tải GPU) thông qua Windows performance counters và truy vấn adapter DXGI. Thông tin này chỉ được xử lý tạm thời trong bộ nhớ để hiển thị widget và không bao giờ được lưu trữ hay gửi đi đâu.

### 3.6 Xem trước Camera (Tùy chọn)

V-Notch có thể hiển thị xem trước camera trực tiếp, chỉ khi bạn chủ động mở tính năng đó. Trong khi hoạt động, các khung hình camera được xử lý cục bộ để hiển thị trên màn hình. **Không có khung hình nào được ghi lại, lưu trữ, chụp ảnh, hoặc truyền đi.** Khi bạn đóng xem trước, camera được giải phóng ngay lập tức. Khi xem trước camera của chính V-Notch đang bật, ứng dụng tự ẩn chấm báo "camera đang dùng" của mình để tránh hiển thị dư thừa.

### 3.7 File Shelf (Tùy chọn)

Khi bạn kéo tệp vào File Shelf, V-Notch ghi lại đường dẫn của mỗi tệp và metadata hệ thống tệp cơ bản (tên, kích thước, loại) để hiển thị và quản lý khay chứa. Ứng dụng dùng `FileSystemWatcher` trên các vị trí đó để giữ khay đồng bộ nếu tệp bị di chuyển hoặc xóa. **Nội dung tệp của bạn không bao giờ bị mở, đọc, sửa đổi, hay truyền đi.** Danh sách đường dẫn tệp được lưu cục bộ trong cài đặt để khay được giữ lại giữa các phiên làm việc (xem Mục 5).

### 3.8 Âm lượng hệ thống & Bộ trộn âm thanh (Audio Mixer)

V-Notch dùng trực tiếp API Windows Core Audio trong mã gốc để đọc âm lượng tổng của hệ thống, theo dõi phiên âm thanh của từng ứng dụng đang mở, và điều chỉnh mức âm lượng tương ứng khi bạn sử dụng thanh trượt trên notch. Không có âm thanh nào bị ghi âm, thu lại hoặc chặn bắt; chỉ mức âm lượng dạng số và định danh phiên âm thanh của các audio endpoint đang hoạt động được đọc và thiết lập.

### 3.9 Trạng thái thiết bị Bluetooth & Mức pin

V-Notch theo dõi các sự kiện kết nối/ngắt kết nối Bluetooth bằng API liệt kê thiết bị của Windows để hiển thị thông báo kết nối (ví dụ khi tai nghe của bạn kết nối) và mức pin của phụ kiện. Ứng dụng đọc tên hiển thị của thiết bị, loại thiết bị (tai nghe, loa, bàn phím...), trạng thái kết nối và phần trăm pin khi được hỗ trợ. Thông tin này chỉ được dùng tạm thời trên màn hình và không được lưu hay truyền đi.

### 3.10 Lịch sử, Chỉ báo & Xem trước Clipboard

V-Notch đăng ký trình lắng nghe định dạng Clipboard của Windows để hiển thị huy hiệu "Copied", xem trước và lưu lịch sử Clipboard. Khi thu thập đang hoạt động (thu thập văn bản, ảnh và tệp được bật mặc định), ứng dụng đọc các định dạng được hỗ trợ và lưu bản sao cục bộ: văn bản thuần, HTML/RTF, ảnh và nội dung tệp/thư mục đã sao chép, kèm thời gian và tên/đường dẫn tệp thực thi của ứng dụng nguồn. Lịch sử vẫn còn sau khi khởi động lại ứng dụng. Bạn cũng có thể nhập mục bằng kéo thả.

Kéo thả ảnh được biểu diễn bằng URL HTTP(S) có thể tải ảnh từ máy chủ nguồn; máy chủ nhận URL được yêu cầu, địa chỉ IP và metadata kết nối thông thường. Việc nhập chủ động này dùng cùng quyền mạng với tra cứu ảnh bìa trực tuyến: chế độ hoàn toàn ngoại tuyến hoặc tắt tra cứu ảnh bìa sẽ chặn yêu cầu; thu hồi quyền sẽ hủy việc đọc phản hồi đang diễn ra. Mỗi lượt tải bị giới hạn 20 MiB, kể cả khi máy chủ không khai báo kích thước. Dữ liệu ảnh nhúng được xử lý cục bộ.

Trước khi đọc nội dung để lưu lịch sử, V-Notch bỏ qua mục có cờ `ExcludeClipboardContentFromMonitorProcessing` hoặc `Clipboard Viewer Ignore`, hoặc DWORD `CanIncludeInClipboardHistory` bằng 0. Cờ lịch sử không đọc được cũng khiến mục bị bỏ qua. Cơ chế này phụ thuộc ứng dụng nguồn cung cấp cờ; không thể nhận diện mọi mật khẩu hay nội dung nhạy cảm. Lịch sử Clipboard không tự động tải nội dung lên. Nội dung bạn dán vào tin nhắn AI trực tuyến rồi gửi sẽ được truyền theo §4.8.

Tạm dừng thu thập trong khay Clipboard hoặc tắt từng loại văn bản/ảnh/tệp trong cài đặt Clipboard để ngừng thu thập mới. Các công tắc này không xóa lịch sử đã lưu. Đường dẫn, thời hạn lưu và cách xóa được mô tả tại §5.7.

### 3.11 Chỉ báo quyền riêng tư (Mic / Camera / Quay màn hình)

Mô phỏng hành vi của iOS/macOS, V-Notch có thể hiển thị một chấm màu nhỏ khi micro, camera, hoặc tính năng quay màn hình của bạn đang được *bất kỳ* ứng dụng nào trên hệ thống sử dụng. Đây chỉ là phản ánh trạng thái cảm biến: xử lý tạm thời trong bộ nhớ và không lưu hay truyền tải bất kỳ thông tin nào.

### 3.12 Tiện ích môi trường (Đồng hồ, Lịch, Hẹn giờ, Bấm giờ & Tiếng ồn trắng)

V-Notch tích hợp sẵn các tiện ích hiển thị giờ hệ thống, ngày tháng, giờ quốc tế, lịch tương tác, bộ đếm ngược / bấm giờ thể thao và trình tạo tiếng ồn trắng (white noise). Toàn bộ quá trình tính toán, đếm giờ và tổng hợp âm thanh đều chạy cục bộ trên thiết bị của bạn.

### 3.13 Cử chỉ & Đầu vào chuột

Để hỗ trợ các thao tác cử chỉ vuốt và nhấp đúp trên notch (chuyển/lùi bài, mở khay tệp, phát/tạm dừng), V-Notch theo dõi di chuyển và nhấp chuột trong phạm vi vùng notch. Đầu vào này được diễn giải cục bộ để nhận diện cử chỉ và không bao giờ bị ghi log hay truyền đi.

### 3.14 Cắt ảnh bìa thông minh trên thiết bị (ONNX)

Nếu được bật, V-Notch dùng mô hình nhận diện đối tượng YOLOX-Nano đi kèm, chạy cục bộ qua ONNX Runtime, để tự động cắt ảnh bìa rộng quanh khuôn mặt hoặc chủ thể bài hát. **Toàn bộ quá trình phân tích ảnh chạy trên thiết bị của bạn. Không có hình ảnh, đầu vào mô hình, hay kết quả nhận diện nào được gửi đi.** Tính năng này không cần kết nối mạng.

---

## 4. Kết nối mạng

Các mục dưới đây mô tả những kết nối do V-Notch khởi tạo. Tùy tính năng, thiết bị có thể kết nối tới cổng mạng nội bộ, dịch vụ bên thứ ba hoặc nhà cung cấp do bạn chọn.

### 4.1 Kiểm tra, Tải bản cập nhật & Xác minh tính toàn vẹn bản phát hành (GitHub)

- V-Notch dùng `https://github.com/w0otdev/V-Notch/releases.atom` để kiểm tra cập nhật và đọc ghi chú phát hành. Nếu nguồn này gặp lỗi, ứng dụng có thể đọc danh sách bản phát hành từ `https://api.github.com/repos/w0otdev/V-Notch/releases`. Việc xác minh mã băm của tệp phát hành sử dụng `https://api.github.com/repos/w0otdev/V-Notch/releases/tags/v{version}`.
- **Tại sao:** Để phát hiện phiên bản V-Notch mới hơn và đối chiếu mã băm tệp nhị phân cục bộ với các tệp `.sha256` đã công bố trên bản phát hành.
- **Dữ liệu gửi đi (kiểm tra cập nhật):** Header HTTP tiêu chuẩn, gồm `User-Agent: V-Notch-Updater` và header `If-None-Match` (ETag) có điều kiện để lưu cache. Tính năng này không gửi metadata media, thông tin đăng nhập hay nội dung tệp cục bộ. Như mọi yêu cầu HTTPS, dịch vụ từ xa có thể thấy thông tin kết nối như địa chỉ IP của bạn.
- **Kiểm tra tính toàn vẹn bản phát hành ở chế độ nền (`AppIntegrityService`):** Khi `AutoCheckUpdates` được bật và `EnableLocalOnlyMode` đang tắt, V-Notch thực hiện truy vấn xác minh tính toàn vẹn bản phát hành ở chế độ nền tới `https://api.github.com/repos/w0otdev/V-Notch/releases/tags/v{version}` với `User-Agent: V-Notch-Integrity-Checker` nhằm đối chiếu mã băm tệp nhị phân cục bộ với các asset `.sha256` đã công bố trên `github.com`, `objects.githubusercontent.com`, và `release-assets.githubusercontent.com`. Khi `AutoCheckUpdates` bị tắt hoặc `EnableLocalOnlyMode` được bật, kiểm tra nền này không chạy.
- **Dữ liệu nhận về:** Tag phiên bản mới nhất, ghi chú phát hành (changelog), URL tải bộ cài, mã băm asset `.sha256`; khi cập nhật còn có manifest đã ký, chữ ký tách rời và bộ cài.
- **Tần suất:** Kiểm tra cập nhật được giới hạn tối đa một lần mỗi 45 giây; phản hồi được cache trong bộ nhớ và xác thực lại bằng ETag.
- **Bảo mật & Tính toàn vẹn:** Từ phiên bản 1.9.2, cập nhật trong ứng dụng bắt buộc dùng HTTPS và manifest có chữ ký ECDSA P-256/SHA-256, được xác minh cục bộ bằng khóa công khai nhúng trong ứng dụng. Phiên bản, tên bộ cài, kích thước và mã băm SHA-256 đã ký phải khớp trước khi chạy bộ cài. Chữ ký thiếu hoặc không hợp lệ và việc hạ phiên bản đều bị từ chối. Authenticode là tùy chọn trừ khi có cấu hình thêm allowlist chứng chỉ; Windows vẫn có thể hiện cảnh báo nhà phát hành không xác định hoặc SmartScreen. Ứng dụng bản cũ dùng cơ chế xác minh cũ cho lần nâng cấp đầu tiên lên phiên bản này.
- **Dữ liệu xác minh:** Manifest, chữ ký tách rời và các tệp mã băm `.sha256` được tải từ các asset GitHub release (`github.com`, `objects.githubusercontent.com`, `release-assets.githubusercontent.com`) và xử lý trong bộ nhớ. Việc xác minh chữ ký và mã băm không liên hệ dịch vụ mới hay tải lên tệp cục bộ, thông tin đăng nhập hoặc mã định danh thiết bị. GitHub và hạ tầng tải xuống có thể thấy thông tin kết nối tiêu chuẩn, gồm địa chỉ IP và header HTTP của bạn.
- **Quyền kiểm soát của bạn:** Việc tải và cài đặt bản cập nhật chỉ xảy ra **khi** bạn chủ động chọn thực hiện. Khi bạn bắt đầu cập nhật, bộ cài tương ứng (`V-Notch-Setup.exe` hoặc `V-Notch-Setup-SelfContained.exe`) được tải từ GitHub Releases về thư mục tạm của bạn và khởi chạy. Tắt `AutoCheckUpdates` hoặc bật `EnableLocalOnlyMode` sẽ vô hiệu hóa cả việc kiểm tra cập nhật nền (`V-Notch-Updater`) và kiểm tra tính toàn vẹn bản phát hành nền (`V-Notch-Integrity-Checker`).

### 4.2 Tra cứu ảnh bìa album & Metadata phương tiện

Khi SMTC không cung cấp ảnh bìa nhúng hoặc thiếu metadata đầy đủ (thường gặp khi nghe nhạc trên trình duyệt web), V-Notch tìm ảnh bìa và thông tin bài hát tương ứng. Tên bài và nghệ sĩ được dùng làm từ khóa tìm kiếm. Tùy nguồn phát, ứng dụng có thể liên hệ:

#### 4.2.1 Metadata & Ảnh bìa YouTube / Google (§4.3.1)
- `https://www.youtube.com/results?...`: quét trang tìm kiếm công khai để tìm video tương ứng.
- `https://www.youtube.com/oembed?...`: xác thực video và lấy tiêu đề cùng URL ảnh thu nhỏ.
- `https://i.ytimg.com/...`: tải ảnh thumbnail.
- `https://www.googleapis.com/youtube/v3/search` và `https://www.googleapis.com/youtube/v3/videos`: các endpoint tìm kiếm và chi tiết video của YouTube Data API v3 chính thức, chỉ dùng **nếu** bạn tự cung cấp khóa YouTube Data API v3 cá nhân trong Cài đặt. Ứng dụng không đi kèm khóa API có sẵn.

#### 4.2.2 Metadata & Ảnh bìa SoundCloud (§4.3.2)
- `https://soundcloud.com/oembed`: endpoint oEmbed của SoundCloud trên `soundcloud.com`, dùng để lấy tiêu đề, tác giả và URL ảnh bìa cho bài hát SoundCloud.
- `https://m.soundcloud.com/search/sounds?q=...` và `https://soundcloud.com/search/sounds?q=...`: tra cứu trang tìm kiếm HTML trên `m.soundcloud.com` và `soundcloud.com` để tìm URL bài hát và ảnh bìa (`i1.sndcdn.com`, `*.sndcdn.com`) khi chỉ có tên bài hát và nghệ sĩ.

#### 4.2.3 Piped / Invidious (Các front-end YouTube thân thiện quyền riêng tư, dùng làm dự phòng)
- Các instance công khai như `pipedapi.kavin.rocks`, `pipedapi.adminforge.de`, `vid.puffyan.us`, `invidious.fdn.fr` và tương tự. Đây là các dịch vụ cộng đồng, chỉ được liên hệ nếu tra cứu chính không thành công.

**Dữ liệu gửi đi:** Tên bài và nghệ sĩ (như một truy vấn tìm kiếm thông thường), hoặc URL/ID video đã phân giải, cùng các header HTTP trình duyệt tiêu chuẩn. **Bên nhận có thể thấy địa chỉ IP kết nối; truy vấn bài hát có thể phản ánh sở thích nghe nhạc.** Ảnh tải về được lưu trong bộ nhớ để hiển thị và không được ghi xuống đĩa.

### 4.3 Lời bài hát đồng bộ

Khi bật tra cứu trực tuyến, V-Notch có thể gửi yêu cầu song song theo thứ tự ưu tiên trong Cài đặt. Sau khi hiển thị lời theo dòng, ứng dụng có thể tiếp tục tìm mốc thời gian cho từng từ hoặc âm tiết. Nhiều dịch vụ có thể nhận thông tin bài hát dù bạn chỉ thấy một kết quả.

Tùy nguồn, yêu cầu có thể chứa tên bài, nghệ sĩ, album, thời lượng, mã bài hát hoặc video và thông tin HTTP thông thường. Dịch vụ nhận yêu cầu thấy địa chỉ IP kết nối. Các dịch vụ tổng hợp có thể chuyển truy vấn tới nguồn khác. Các địa chỉ mà ứng dụng có thể liên hệ gồm

- BetterLyrics / Portato (`lyrics-api.boidu.dev`), BiniLyrics (`lyrics-api.binimum.org`), PaxSenix (`lyrics.paxsenix.org`), Qobuzify (`api.qobuzify.app`), Apple (`itunes.apple.com`).
- LyricsPlus (`lyricsplus.prjktla.workers.dev`, `lyrics-plus-backend.vercel.app`), SimpMusic (`api-lyrics.simpmusic.org`), Unison (`unison.boidu.dev`, `unison.betterlyrics.org`).
- KuGou (`lyrics.kugou.com`), LRCLIB (`lrclib.net`), Musixmatch (`apic-desktop.musixmatch.com`), Genius (`genius.com`), Megalobiz (`www.megalobiz.com`), YouTube Music (`music.youtube.com`), YouTube (§4.4).

Ứng dụng lưu tạm lời và mốc thời gian trong RAM. Bạn có thể tắt tra cứu lời bài hát trực tuyến trong Cài đặt để ngừng các truy vấn mới.

### 4.4 Phụ đề & Captions YouTube (Innertube) và Xác minh tính toàn vẹn bản phát hành

- **Điểm đến (Phụ đề YouTube / Innertube, §4.2.2):** `https://www.youtube.com/youtubei/v1/player` và các endpoint phụ đề theo thời gian công khai của YouTube (`https://www.youtube.com/api/timedtext?...`).
- **Tại sao:** Để lấy phụ đề/captions theo thời gian thực khi bạn nghe nhạc hoặc xem video trên YouTube và đã bật tính năng phụ đề YouTube.
- **Dữ liệu gửi đi:** Các yêu cầu tới `https://www.youtube.com/youtubei/v1/player` gửi ID video YouTube kèm ngữ cảnh client YouTube Android (`ANDROID` phiên bản client `20.10.38`) và `User-Agent: com.google.android.youtube/20.10.38 (Linux; U; Android 14)` để lấy danh sách track phụ đề khả dụng. Không có thông tin đăng nhập hay cookie tài khoản người dùng nào được gửi trong lệnh gọi này; bên nhận thấy ID video, header client `com.google.android.youtube` và metadata kết nối như địa chỉ IP của bạn.
- **Dữ liệu nhận về:** Văn bản phụ đề theo thời gian, chỉ dùng tạm thời trong bộ nhớ để hiển thị.
- **Xác minh tính toàn vẹn bản phát hành (`AppIntegrityService`):** Như trình bày tại §4.1, khi `AutoCheckUpdates` được bật và `EnableLocalOnlyMode` đang tắt, V-Notch cũng thực hiện truy vấn xác minh tính toàn vẹn bản phát hành ở chế độ nền tới `https://api.github.com/repos/w0otdev/V-Notch/releases/tags/v{version}` với `User-Agent: V-Notch-Integrity-Checker` để đối chiếu mã băm tệp nhị phân cục bộ với các asset `.sha256` đã công bố trên `github.com`, `objects.githubusercontent.com`, và `release-assets.githubusercontent.com`. Khi `AutoCheckUpdates` bị tắt hoặc `EnableLocalOnlyMode` được bật, kiểm tra nền này không chạy.

### 4.5 Spotify Canvas (Thử nghiệm, chủ động bật)

Canvas và quyền truy cập mạng/đăng nhập của tính năng **mặc định tắt**. Trước khi bật, bạn phải chủ động xác nhận thông báo trong ứng dụng về cookie phiên, phương thức truy cập không chính thức và khả năng bị hạn chế dịch vụ/tài khoản. Cấu hình cũ hoặc nhập từ tệp không được dùng làm xác nhận. Tắt Canvas hoặc thu hồi quyền mạng sẽ xóa xác nhận, hủy yêu cầu do ứng dụng quản lý và đóng đăng nhập. Cookie mã hóa trên máy được giữ lại; dùng **Ngắt kết nối** để xóa cookie. Bật lại yêu cầu xác nhận mới. Sự đồng ý là cơ chế kiểm soát trong sản phẩm, không phải chấp thuận từ Spotify; xem [Hướng dẫn người dùng Spotify](https://www.spotify.com/us/legal/user-guidelines/).

Khi bạn chọn **Kết nối Spotify**, V-Notch mở trang đăng nhập chính thức của Spotify trong một hồ sơ Microsoft Edge WebView2 tạm thời. Sau khi đăng nhập, ứng dụng chỉ đọc cookie phiên `sp_dc`, xóa hoàn toàn hồ sơ trình duyệt tạm và lưu cookie đã mã hóa bằng Windows DPAPI cho tài khoản người dùng Windows hiện tại. Cookie này không bao giờ được gửi đến bất kỳ máy chủ nào của V-Notch hay máy chủ thu thập dữ liệu nào.

Khi Canvas được bật, phiên được gửi đến Spotify (`open.spotify.com`) để lấy access token ngắn hạn. V-Notch gửi tên bài và nghệ sĩ cùng token đó tới dịch vụ danh mục của Spotify (`api-partner.spotify.com`) để tìm Spotify track ID. Nếu tra cứu này không khả dụng, ứng dụng gửi tên bài, nghệ sĩ và thời lượng tới Musixmatch (`apic-desktop.musixmatch.com`) làm phương án dự phòng. Sau đó, ứng dụng yêu cầu metadata Canvas từ Spotify (`spclient.wg.spotify.com`) và phát video trực tiếp từ mạng phân phối nội dung `*.scdn.co` của Spotify. Các tài nguyên web player Spotify công khai (`open.spotify.com`, `open.spotifycdn.com`) có thể được tải để duy trì tính tương thích của truy vấn; các yêu cầu này không chứa phiên hay metadata bài hát. Giá trị tương thích để tạo token và hash truy vấn ban đầu đi kèm ứng dụng trong `Assets/MediaProtocols.json`, với giá trị dự phòng nhúng sẵn. Chúng được duy trì qua bản cập nhật ứng dụng, không yêu cầu người dùng sửa cấu hình; ứng dụng không kết nối tới máy chủ secret/cấu hình riêng. Cơ chế tự tìm hash truy vấn từ tài nguyên web player Spotify công khai vẫn được giữ.

Bạn có thể ngắt kết nối Spotify bất kỳ lúc nào trong Cài đặt. Thao tác này sẽ xóa vĩnh viễn phiên đã lưu khỏi V-Notch. Nếu xác thực thất bại hoặc bài hát không có Canvas, ứng dụng tự động chuyển về hình nền lời bài hát thông thường.

### 4.6 Tải mô hình dịch cục bộ & Quy đổi tỷ giá tiền tệ trực tiếp

- **Tải mô hình dịch cục bộ (`huggingface.co`):** Khi bạn chủ động chọn tải mô hình dịch cục bộ trong Cài đặt, V-Notch tải trọng số mô hình qua HTTPS từ Hugging Face (`huggingface.co`, `*.huggingface.co`, `*.hf.co` tại `https://huggingface.co/{repo}/resolve/{rev}/{path}`). Phiên bản kho lưu trữ (revision), kích thước byte dự kiến và mã băm SHA-256 đều được cố định sẵn trong ứng dụng; V-Notch xác minh mã băm SHA-256 cục bộ trước khi cài đặt mô hình vào `%LOCALAPPDATA%\V-Notch\translation-models\<model-id>\`. Hugging Face nhận địa chỉ IP và các header HTTP tiêu chuẩn của bạn, không bao giờ nhận văn bản bạn chọn hay nội dung clipboard. Sau khi tải xong, toàn bộ quá trình nhận diện ngôn ngữ và suy luận dịch thuật chạy hoàn toàn ngoại tuyến trên thiết bị của bạn. Mô hình khả dụng gồm SMaLL-100 INT8. Khi bạn chọn tóm tắt, ứng dụng xử lý văn bản gốc hoặc bản dịch trên máy.
- **Tra cứu tỷ giá hối đoái trực tiếp (`api.frankfurter.dev`):** Khi bạn dùng tính năng quy đổi tiền tệ trong máy tính Spotlight hoặc công cụ dịch (ví dụ `100 USD to EUR`) và truy cập mạng được cho phép, V-Notch truy vấn tỷ giá hiện tại từ `https://api.frankfurter.dev/v2/rate/{from}/{to}` (`api.frankfurter.dev`). Chỉ mã tiền tệ ISO gồm ba chữ cái và các header HTTP tiêu chuẩn được gửi đi; số tiền cụ thể được nhân tính toán cục bộ trên máy của bạn. Bật chế độ hoàn toàn ngoại tuyến (`EnableLocalOnlyMode`) sẽ chặn cả việc tải mô hình từ Hugging Face lẫn tra cứu tỷ giá qua `api.frankfurter.dev`.

### 4.7 Thời tiết (Tùy chọn)

Khi bạn bật widget thời tiết, V-Notch chỉ thực hiện các yêu cầu mạng **sau khi** bạn đã chủ động bật tính năng này. Widget thời tiết **tắt theo mặc định**; không có yêu cầu liên quan đến thời tiết nào được thực hiện khi cài đặt mới cho đến khi bạn bật nó.

- **Định vị dựa trên IP (mặc định):** `https://ipwho.is/`: Vị trí gần đúng (vĩ độ, kinh độ, thành phố) của bạn được xác định từ địa chỉ IP. Đây là ước lượng địa lý thô dựa trên khu vực đăng ký của dải IP, không phải vị trí GPS chính xác. Chỉ kết nối HTTPS được sử dụng.
- **Nhập thành phố thủ công (tùy chọn):** Nếu bạn nhập tên thành phố thủ công, `https://geocoding-api.open-meteo.com/v1/search` được dùng để phân giải tên thành tọa độ. Khi có thành phố thủ công, hoàn toàn không có tra cứu IP nào được thực hiện.
- **Dự báo thời tiết:** `https://api.open-meteo.com/v1/forecast`: Tọa độ vĩ độ/kinh độ (từ IP hoặc nhập tay) được gửi tới Open-Meteo để lấy nhiệt độ hiện tại, mã thời tiết, nhiệt độ cao/thấp trong ngày và múi giờ.
- **Tần suất:** Mỗi 15 phút khi widget thời tiết đang hoạt động. Các yêu cầu lập tức dừng lại khi bạn tắt tính năng.

Cả hai dịch vụ trên đều là bên thứ ba độc lập với chính sách bảo mật riêng:
- [ipwho.is/privacy](https://ipwho.is/privacy)
- [open-meteo.com/privacy](https://open-meteo.com/privacy)

**Dữ liệu gửi đi:** Địa chỉ IP của bạn (tới ipwho.is), hoặc tên thành phố (tới Open-Meteo geocoding), và tọa độ vĩ độ/kinh độ (tới Open-Meteo forecast). Không có dữ liệu cá nhân nào khác được gửi.

---

### 4.8 Spotlight AI (Tùy chọn)

Với OpenAI, Gemini, Claude và DeepSeek, khi bạn gửi tin nhắn AI, V-Notch gửi nội dung, ngữ cảnh hội thoại gần đây và model đã chọn trực tiếp qua HTTPS tới nhà cung cấp. Khóa API được gửi trong header xác thực. Yêu cầu không đi qua máy chủ V-Notch và HTTP client này không tự động đi theo chuyển hướng.

| Nhà cung cấp | Địa chỉ API | Mục đích |
| --- | --- | --- |
| OpenAI | `api.openai.com/v1/chat/completions` | Phản hồi AI |
| Google Gemini | `generativelanguage.googleapis.com/v1beta/models/...` | Phản hồi AI |
| Anthropic Claude | `api.anthropic.com/v1/messages` | Phản hồi AI |
| DeepSeek | `api.deepseek.com/chat/completions` | Phản hồi AI |
| DeepSeek | `api.deepseek.com/user/balance` | Tra cứu số dư khi bạn yêu cầu làm mới |

Mở Spotlight, chọn AI làm chế độ mặc định hoặc nhập chữ mà chưa gửi không tự gửi câu hỏi AI. Chế độ Search vẫn xử lý cục bộ. AI không tự đính kèm tệp, clipboard hay ảnh màn hình; nội dung bạn dán rồi gửi sẽ trở thành một phần tin nhắn. Hội thoại được mở lại có thể bao gồm metadata phản hồi riêng của Gemini để tiếp tục cuộc trò chuyện.

Nhà cung cấp được chọn nhận nội dung gửi, thông tin xác thực, địa chỉ IP và metadata HTTP thông thường. Việc lưu giữ, huấn luyện, xử lý quốc tế và các quyền kiểm soát tài khoản phụ thuộc chính sách hiện hành, gói dịch vụ hoặc cài đặt tài khoản của họ. Mã hóa cục bộ không ngăn nhà cung cấp xử lý nội dung đã gửi. Trước khi gửi thông tin nhạy cảm, hãy xem [chính sách OpenAI](https://openai.com/policies/), [điều khoản Gemini API](https://ai.google.dev/gemini-api/terms), [điều khoản thương mại Anthropic](https://www.anthropic.com/legal/commercial-terms) và [chính sách quyền riêng tư DeepSeek](https://platform.deepseek.com/downloads/DeepSeek%20Privacy%20Policy.html).

Thanh usage giữ số liệu do nhà cung cấp trả về trong bộ nhớ: token của yêu cầu gần nhất, quota tốc độ tại thời điểm phản hồi từ header OpenAI/Claude được hỗ trợ và số dư DeepSeek khi bạn yêu cầu tra cứu. Đây không phải tổng sử dụng tài khoản hay ngân sách tháng. Thông tin không có được ẩn; phản hồi bị ngắt có thể thiếu số liệu. Các số liệu này không được lưu vào lịch sử chat. Chế độ ngoại tuyến và tùy chọn Cho phép AI trực tuyến chặn cả tin nhắn AI chủ động và làm mới số dư.

### 4.8.1 Theo dõi hạn mức tài khoản AI (Chủ động bật)

Tính năng theo dõi hạn mức mặc định tắt và độc lập với hội thoại Spotlight. Khi bạn bật, V-Notch chạy một phiên chỉ đọc của Codex CLI đã cài để lấy hạn mức gói của tài khoản hiện đăng nhập qua giao thức app-server chính thức, tối đa một lần mỗi hai phút. Codex tự xử lý xác thực và gửi yêu cầu hạn mức đến dịch vụ OpenAI/Codex. V-Notch không sao chép thông tin xác thực, đọc cookie phiên, gửi lời nhắc hay tạo lượt AI. Nhãn tài khoản, gói và các chu kỳ hạn mức nhận được chỉ giữ trong bộ nhớ để hiển thị. Tắt theo dõi, bật chế độ chỉ cục bộ hoặc thu hồi quyền AI trực tuyến sẽ hủy việc cập nhật Codex.

Kết nối Claude Code được cài riêng qua **Kết nối Claude Code**. Thao tác này thêm cầu nối thanh trạng thái của V-Notch vào cài đặt người dùng Claude khi chưa có thanh tùy chỉnh, đồng thời giữ bản sao lưu cài đặt trên máy. Cầu nối nhận dữ liệu thanh trạng thái theo tài liệu Claude Code nhưng chỉ lưu phần trăm hạn mức, thời điểm đặt lại và thời điểm ghi nhận vào `%LOCALAPPDATA%\V-Notch\ai-usage\claude.json`. Không lưu lời nhắc, thông tin xác thực, mã phiên hay đường dẫn bản ghi hội thoại. V-Notch đọc tệp cục bộ mỗi 30 giây khi bật theo dõi; thao tác này không cần mạng. Dữ liệu phản ánh phiên Claude Code báo cáo gần nhất và có thể cũ khi không sử dụng. Tắt theo dõi sẽ dừng đọc; **Gỡ cầu nối Claude** xóa cấu hình thanh trạng thái do V-Notch quản lý và mẫu đã lưu, giữ nguyên cấu hình tùy chỉnh thay thế. Khởi động lại Claude Code sau khi đổi cấu hình. Nếu tự tích hợp cầu nối vào tập lệnh riêng, bạn cần tự xóa lời gọi đó. Các bản sao lưu cài đặt vẫn nằm dưới quyền kiểm soát của bạn.

Không có dữ liệu hạn mức nào được tải lên máy chủ V-Notch hay dịch vụ phân tích. Liên kết quản lý sử dụng mở trình duyệt theo quyền mở liên kết ngoài. Xem [hướng dẫn hạn mức AI](AI_ACCOUNT_USAGE.md) để biết cách thiết lập và gỡ kết nối.

### 4.9 Các bên thứ ba

Các dịch vụ nêu trên (Spotify, GitHub, Google/YouTube, các instance Piped/Invidious, SoundCloud, các nguồn lời bài hát ở §4.3, ipify, Hugging Face, Frankfurter API, ipwho.is, Open-Meteo, và nhà cung cấp AI bạn chọn) là các bên thứ ba độc lập với chính sách bảo mật riêng của họ. Khi V-Notch liên hệ với họ, địa chỉ IP của bạn sẽ hiển thị với dịch vụ đó, như với mọi yêu cầu web thông thường. V-Notch không kiểm soát hoạt động độc lập của các dịch vụ này; trách nhiệm pháp lý của từng bên phụ thuộc pháp luật và hoàn cảnh thực tế. Nếu muốn tránh các tra cứu này, bạn có thể tắt các tính năng ảnh bìa/lời bài hát/phụ đề/Canvas/thời tiết và kiểm tra cập nhật, tránh tải mô hình, quy đổi tiền tệ, gửi tin nhắn AI hoặc làm mới số dư (§4.8), hoặc bật Chế độ hoàn toàn ngoại tuyến (`EnableLocalOnlyMode`).

### 4.10 Control Center

**Dữ liệu trên máy.** Để hiển thị trạng thái, V-Notch đọc thông tin do Windows và thiết bị cung cấp, gồm tên và trạng thái bộ điều hợp mạng, mạng Wi-Fi lân cận, địa chỉ IP và MAC, cổng mạng, DNS, proxy, màn hình, tên thiết bị Bluetooth và mức pin từ thiết bị hoặc đầu thu USB tương thích.

**Đo độ trễ.** Khi mở menu Mạng hoặc chọn đo lại, ứng dụng thử kết nối TCP tới cổng mạng nếu xác định được và tới `1.1.1.1` (Cloudflare). Bên nhận có thể thấy địa chỉ IP nguồn và thời điểm kết nối. Phép đo dùng thời gian thiết lập kết nối, không gửi danh sách mạng Wi-Fi hay tên thiết bị. Chế độ hoàn toàn ngoại tuyến bỏ qua `1.1.1.1` nhưng vẫn cho phép đo tới cổng mạng.

**Sao chép IP công khai.** Chỉ khi bạn chọn lệnh này, V-Notch mới yêu cầu `https://api.ipify.org` trả về địa chỉ IP mà dịch vụ nhìn thấy. ipify nhận IP và thông tin yêu cầu HTTPS thông thường. Chế độ hoàn toàn ngoại tuyến chặn tra cứu này. Khi bạn sao chép địa chỉ hoặc kết quả đo, lịch sử clipboard và ứng dụng khác có thể lưu nội dung đó.

**Cấu hình mạng.** Nếu bạn đổi DNS, Windows có thể gửi các tên miền cần phân giải đến dịch vụ đã chọn, gồm Cloudflare, Google, Quad9 hoặc AdGuard. Cấu hình này có thể tiếp tục áp dụng sau khi thoát V-Notch. Bạn có thể chọn lại DNS tự động hoặc khôi phục cấu hình trước đó trong Windows.

## 5. Lưu trữ dữ liệu cục bộ

Toàn bộ dữ liệu lưu trữ lâu dài do V-Notch tạo ra chỉ nằm duy nhất trên thiết bị của bạn.

Thư mục dữ liệu cục bộ chính là `%LOCALAPPDATA%\V-Notch\`. Khi khởi động, ứng dụng thử chuyển dữ liệu cũ từ `%LOCALAPPDATA%\VNotch\` sang đây trước khi mở các kho dữ liệu. Tệp đã có tại đích được giữ nguyên; dữ liệu cũ bị xung đột được giữ trong `legacy-migration-conflicts` dưới thư mục chính. Tệp chưa chuyển được vẫn ở thư mục cũ để thử lại sau. Các bản phục hồi không tự hết hạn.

Việc dọn tệp tạm định kỳ giữ nguyên lịch sử chat, lịch sử cách ly `.corrupt`, bản xung đột di chuyển, cài đặt/bản sao lưu, model dịch đã cài và phần tải model có thể tiếp tục. Lịch sử Clipboard có quy tắc lưu riêng (§5.7). Trình gỡ cài đặt thử xóa cả hai thư mục cục bộ và thư mục roaming; tệp bị khóa hoặc lỗi xóa có thể để lại dữ liệu, vì vậy hãy kiểm tra các vị trí này khi cần xóa hết dữ liệu cục bộ.

### 5.1 Cài đặt (`%APPDATA%\V-Notch\settings.json`)

Lưu các tùy chọn của bạn: kích thước và vị trí notch, kiểu giao diện và tùy chỉnh Liquid Glass, bật/tắt thông báo, ngôn ngữ, hành vi khởi động cùng Windows, đường dẫn tệp trong File Shelf và các cờ tính năng. Tệp cài đặt có thể chứa YouTube API key nếu bạn tự cung cấp và phiên Spotify nếu bạn chọn Kết nối Spotify. Các thông tin xác thực này, bao gồm khóa nhà cung cấp AI tùy chọn (§5.6), được mã hóa bằng Windows DPAPI (Data Protection API) trước khi ghi xuống đĩa cho tài khoản Windows hiện tại, phụ thuộc bảo mật tài khoản và hệ điều hành. Nếu DPAPI không khả dụng, các giá trị nhạy cảm này sẽ không được lưu.

### 5.2 Lịch sử sử dụng Spotlight (`%APPDATA%\V-Notch\spotlight-usage.json`)

Lưu danh sách các ứng dụng và mục bạn đã mở từ Spotlight (ID, tiêu đề, đường dẫn mục tiêu, số lần mở và mốc thời gian) để xếp hạng gợi ý nhanh. Tệp này giới hạn tối đa 100 mục, lưu cục bộ và không được V-Notch chủ đích gửi tới nhà cung cấp ngoài, trừ ngoại lệ nêu rõ.

### 5.3 Bộ nhớ đệm nguồn phát (`%APPDATA%\V-Notch\source_cache.json`)

Lưu ánh xạ theo cơ chế LRU (tối đa 500 mục) giữa tên bài hát đã phát và nguồn media tương ứng (ví dụ YouTube/SoundCloud) để tránh phải tìm kiếm trực tuyến lặp lại cho các bài hát bạn thường xuyên nghe.

### 5.4 Nhật ký chẩn đoán và báo cáo lỗi (`vnotch-debug.log` và `vnotch-crash.log`)

Cả nhật ký chẩn đoán (`vnotch-debug.log`, tự động xoay vòng sang `vnotch-debug.log.old` khi đạt khoảng 5 MB) và báo cáo sự cố cục bộ (`vnotch-crash.log`, xoay vòng sang `vnotch-crash.log.old` khi đạt khoảng 1 MB) đều **chỉ** được ghi xuống đĩa khi người dùng bật tính năng ghi nhật ký chẩn đoán (`EnableDiagnosticLogging`). Khi `EnableDiagnosticLogging` tắt, không tệp nào trong hai tệp này được ghi.

- **Các đường dẫn lưu trữ khả dĩ:** Tùy thuộc quyền ghi thư mục và giai đoạn khởi động, V-Notch phân giải đường dẫn tệp nhật ký tại ba vị trí cục bộ:
  1. `%APPDATA%\V-Notch\vnotch-debug.log` và `%APPDATA%\V-Notch\vnotch-crash.log`
  2. `AppContext.BaseDirectory\vnotch-debug.log` và `AppContext.BaseDirectory\vnotch-crash.log` (thư mục chương trình của ứng dụng)
  3. `%TEMP%\vnotch-debug.log` và `%TEMP%\vnotch-crash.log` (cùng các bản sao lưu xoay vòng `.old` tương ứng)
- **Nội dung `vnotch-debug.log`:** Ghi lại các sự kiện kỹ thuật và lỗi phát sinh để hỗ trợ chẩn đoán sự cố. Do tính chất ghi log, tệp này có thể vô tình chứa tên/nghệ sĩ của các bài hát bạn đã nghe, truy vấn tìm lời bài hát, và tiêu đề cửa sổ đã khớp (ví dụ tiêu đề tab trình duyệt).
- **Nội dung `vnotch-crash.log`:** Chỉ được ghi khi xảy ra ngoại lệ chưa được xử lý (unhandled exception) trong lúc `EnableDiagnosticLogging` đang bật. Mỗi bản ghi lỗi bao gồm mốc thời gian UTC, ID tiến trình (process ID), ID và tên luồng (thread name), phiên bản hệ điều hành và CLR, tên máy (`MachineName`), nguồn phát sinh lỗi, loại ngoại lệ, thông điệp lỗi, ngăn xếp lệnh gọi (stack trace), các ngoại lệ bên trong (inner exceptions), và các mục `Exception.Data` đã được làm sạch (các khóa nhạy cảm như token, key, secret, password, authorization, cookie, session đều bị che thành `[REDACTED]` và giá trị dài bị cắt ngắn).
- **Lưu giữ cục bộ & xóa nhật ký:** **V-Notch không bao giờ tự động gửi `vnotch-debug.log` hay `vnotch-crash.log` qua mạng.** Khi bạn nhấn nút **Xóa nhật ký (Clear log)** trong Cài đặt (`RuntimeLog.ClearLogAsync`), ứng dụng sẽ xóa cả `vnotch-debug.log` và `vnotch-crash.log` (bao gồm cả các tệp sao lưu `.old`) trên tất cả các vị trí lưu trữ (`%APPDATA%\V-Notch\`, `AppContext.BaseDirectory`, và `%TEMP%\`).

### 5.5 Mô hình ONNX tùy chọn

Nếu có, tệp mô hình cắt ảnh thông minh (`yolox_nano.onnx`) được lưu cục bộ cùng với ứng dụng và chỉ dùng cho mục đích phân tích nhận diện hình ảnh trực tiếp trên thiết bị.

Để xóa dữ liệu do ứng dụng quản lý, hãy ngắt kết nối Spotify trong Cài đặt nếu có, thoát V-Notch, rồi kiểm tra và xóa `%APPDATA%\V-Notch\`, `%LOCALAPPDATA%\V-Notch\`, thư mục cũ `%LOCALAPPDATA%\VNotch\` nếu còn và thư mục cài đặt. Hai thư mục cục bộ chứa cả lịch sử Clipboard, lịch sử/bản phục hồi AI và model dịch. Cần kiểm tra riêng cache, bản sao lưu và dữ liệu đã xuất; xóa thư mục ứng dụng không xóa các bản sao này.

---

### 5.6 Khóa API và lịch sử hội thoại Spotlight AI

Khóa API được lưu trong `%APPDATA%\V-Notch\settings.json`, mã hóa bằng Windows DPAPI cho tài khoản Windows hiện tại. Khóa được loại khỏi bản xuất cài đặt; nhập cài đặt không thay thế khóa AI đang lưu trên máy. Cài đặt cũng lưu nhà cung cấp/model, chế độ Spotlight mặc định và tốc độ hiện chữ. Bản sao lưu cài đặt luân phiên có thể giữ khóa mã hóa cũ; xóa khóa khỏi cài đặt hiện tại không thu hồi khóa hoặc xóa các bản sao này. Hãy thu hồi khóa không còn dùng hoặc bị lộ tại bảng điều khiển nhà cung cấp.

Lịch sử AI được lưu riêng tại `%LOCALAPPDATA%\V-Notch\spotlight-chats.enc`. Tệp mã hóa chứa hội thoại, nhà cung cấp/model, bản nháp, thời gian cập nhật, nội dung tin nhắn, trạng thái phản hồi chưa hoàn tất và metadata Gemini đã lưu nếu có. Trong lúc lưu có thể tồn tại tệp tạm đã mã hóa. Windows DPAPI mã hóa lịch sử cho tài khoản Windows hiện tại. Nếu không giải mã được hoặc nội dung không hợp lệ, ứng dụng thử đổi tên tệp mã hóa gốc thành `spotlight-chats.enc.<id>.corrupt`, rồi cho phép lưu lịch sử mới. Nếu việc đọc hoặc cách ly thất bại, ứng dụng giữ nguyên tệp gốc và chặn lưu cho đến khi thử lại thành công. Lịch sử đã lưu và tệp cách ly không có thời hạn tự động xóa theo tuổi dữ liệu.

Xóa hội thoại sẽ ghi lại lịch sử cục bộ khi thao tác lưu thành công. Tạo chat mới không xóa chat cũ; xóa lịch sử khởi chạy Spotlight không xóa hội thoại AI. Xóa hội thoại không xóa bản cách ly hoặc bản giữ lại do xung đột di chuyển dữ liệu. Xóa cục bộ không phải xóa an toàn và không xóa bản sao lưu hệ điều hành hoặc dữ liệu phía nhà cung cấp. Sau khi đóng ứng dụng, bạn có thể xóa tệp lịch sử, các tệp tạm/cách ly liên quan và bản phục hồi cũ để dọn kho dữ liệu này. Khi kiểm tra dữ liệu theo Mục 11, hãy kiểm tra cả hai thư mục cục bộ.

DPAPI bảo vệ dữ liệu khi lưu trên đĩa, không bảo vệ trước phần mềm chạy dưới tài khoản của bạn hoặc thiết bị/tài khoản đã bị xâm nhập. Khóa và nội dung chat phải có trong bộ nhớ khi sử dụng. Đây không phải mã hóa đầu cuối đối với nhà cung cấp AI. Nhật ký AI được thiết kế để ghi nhà cung cấp, trạng thái và loại lỗi thay vì câu hỏi hay toàn bộ nội dung lỗi từ nhà cung cấp; che thông tin xác thực là biện pháp giảm rủi ro, không đảm bảo mọi nhật ký đều không có dữ liệu nhạy cảm.

### 5.7 Lịch sử Clipboard (`%LOCALAPPDATA%\V-Notch\Clipboard\`)

Thư mục con `items` lưu lịch sử thông thường: JSON metadata/nội dung, ảnh và bản sao cục bộ của tệp/thư mục. V-Notch tự động mã hóa mục mới bằng AES-GCM. Windows DPAPI bảo vệ khóa cho tài khoản hiện tại. Tùy chọn mã hóa tệp lịch sử cũ áp dụng cho các bản sao còn ở dạng rõ trên máy, tên nhãn và thứ tự danh mục. Các tệp đã mã hóa vẫn được bảo vệ khi tắt tùy chọn này. Chuyển mục sang Personal sẽ mã hóa nội dung và metadata trong `personal` bằng AES-GCM; kho dùng mã sáu chữ số cùng một bí mật được Windows DPAPI bảo vệ cho tài khoản Windows hiện tại. Các mục tự động thu thập không được đưa vào Personal mặc định. Nội dung đã mở khóa có mặt trong bộ nhớ; sao chép/kéo thả tệp Personal tạo bản xuất tạm đã giải mã tại `exports\personal`.

Các mục không ghim, không lưu trữ (Archived), không thuộc Personal và quá thời hạn đã chọn (1–90 ngày, mặc định 30 ngày) được dọn khi khởi động, khi lưu thay đổi thời hạn và định kỳ mỗi giờ. Các mục ghim, Archived và Personal được giữ đến khi bạn xóa. Ứng dụng thử dọn bản xuất cũ khi khởi động và định kỳ; tệp đang được sử dụng có thể làm chậm việc xóa. Thư mục gốc còn chứa `staging`, `exports` và cấu hình kho Personal.

Xóa từng mục trong khay Clipboard; thao tác đặt lại Personal xóa kho Personal cùng nội dung bên trong. Để xóa toàn bộ lịch sử Clipboard, **thoát V-Notch trước**, rồi xóa `%LOCALAPPDATA%\V-Notch\Clipboard\` cùng các thư mục con. Chỉ xóa `%APPDATA%\V-Notch\` không xóa lịch sử Clipboard. Tạm dừng, công tắc loại nội dung và chế độ Strict Local-Only không xóa lịch sử đã lưu. Xóa dữ liệu không ghi đè an toàn và không xóa bản sao lưu, bản đã xuất hay lịch sử Clipboard của ứng dụng khác.

## 6. Dữ liệu mà V-Notch KHÔNG thu thập

V-Notch **không được thiết kế để**:
- bán dữ liệu cá nhân hoặc chia sẻ dữ liệu để quảng cáo hành vi; việc truyền dữ liệu chức năng cho nhà cung cấp độc lập được mô tả tại Mục 4;
- chạy các công cụ analytics, telemetry, theo dõi hành vi, hay tạo dấu vân tay thiết bị (fingerprinting);
- tự động gửi báo cáo sự cố hoặc số liệu thống kê sử dụng qua mạng (báo cáo lỗi cục bộ `vnotch-crash.log` chỉ được ghi trên đĩa khi `EnableDiagnosticLogging` đang bật và không bao giờ được tải lên, xem §5.4);
- ghi âm thanh, quay video, hoặc chụp ảnh lưu trữ nội dung màn hình;
- đọc, tải lên, hay sao lưu nội dung bên trong các tệp tin của bạn;
- truy cập tọa độ GPS chính xác của thiết bị;
- tạo tài khoản, hồ sơ cá nhân, hay mã định danh quảng cáo;
- tự động tải nội dung lịch sử Clipboard lên (lưu trữ cục bộ được mô tả tại §5.7);
- gửi từ khóa Spotlight Search, dữ liệu chỉ mục tệp hay văn bản dịch cục bộ qua mạng; tin nhắn AI bạn chủ động gửi (§4.8), việc tải mô hình từ Hugging Face (§4.6) và tra cứu tỷ giá tiền tệ trực tiếp (§4.6) là các tính năng riêng biệt;
- bán, cho thuê, hoặc "chia sẻ" (theo định nghĩa của CCPA/CPRA và các luật tương tự) bất kỳ thông tin cá nhân nào trong phạm vi xác minh được đối với ứng dụng chính thức; dữ liệu bạn tự gửi tới GitHub được xử lý theo chính sách của GitHub.

---

## 7. Bảng tham chiếu quyền & API

| Quyền / API | Mục đích | Bắt buộc? |
|---|---|---|
| **Media Session (SMTC)** | Hiển thị metadata phương tiện đang phát & điều khiển phát nhạc | Có (tính năng cốt lõi) |
| **Audio Endpoint (Core Audio)** | Đọc & điều chỉnh mức âm lượng tổng và âm lượng từng ứng dụng | Có (tính năng cốt lõi) |
| **DirectX 11 / DXGI / Magnification** | Lấy mẫu nền màn hình cục bộ cho khúc xạ quang học Liquid Glass | Tùy chọn (hiệu ứng hình ảnh) |
| **Windows Search / Everything IPC** | Tìm kiếm tệp tin và ứng dụng cục bộ trong Spotlight (`Alt + Space`) | Tùy chọn |
| **Truy cập Internet** | Kiểm tra cập nhật & tính toàn vẹn, tra cứu ảnh bìa/metadata & lời bài hát, phụ đề, quy đổi tiền tệ, tải model, dự báo thời tiết | Tùy chọn |
| **Camera (DirectShow / MediaFoundation)** | Xem trước camera trực tiếp ngay trong notch | Opt-in (tùy chọn bật) |
| **Hệ thống tệp (File System)** | Khay chứa tệp tạm thời File Shelf (kéo và thả) | Opt-in (tùy chọn dùng) |
| **UI Automation** | Phát hiện URL phát nhạc trong trình duyệt được hỗ trợ; đọc văn bản được chọn cho tính năng dịch trực tiếp | Phục vụ phát hiện media & dịch tùy chọn |
| **Bluetooth (Liệt kê thiết bị)** | Thông báo kết nối/ngắt kết nối thiết bị & mức pin phụ kiện | Tùy chọn |
| **Trình lắng nghe Clipboard** | Lịch sử Clipboard cục bộ, hoạt ảnh "Copied" & huy hiệu xem trước | Tùy chọn |
| **Windows Performance Counters** | Đo thông số phần cứng thời gian thực (CPU, RAM, GPU) | Tùy chọn |

---

## 8. Quyền kiểm soát riêng tư & Chế độ ngoại tuyến

Mục **Cài đặt -> Quyền riêng tư** cho phép kiểm soát độc lập các tính năng AI trực tuyến, phụ đề, Spotify Canvas/đăng nhập, thời tiết và lịch sử trò chuyện AI, bên cạnh các tùy chọn ảnh bìa, lời bài hát, kiểm tra trình duyệt và ghi nhật ký. Chế độ hoàn toàn ngoại tuyến (Strict Local-Only Mode) ghi đè các quyền trực tuyến, hủy các yêu cầu do ứng dụng quản lý (bao gồm cả phản hồi đang truyền phát), chặn các yêu cầu AI, tra cứu số dư và cập nhật thủ công, đồng thời chặn các liên kết trực tuyến mở từ trong ứng dụng. Khi tắt chế độ ngoại tuyến, các lựa chọn riêng lẻ của bạn sẽ được khôi phục. Việc tắt lưu lịch sử AI sẽ bắt đầu một phiên làm việc chỉ lưu trên bộ nhớ RAM (xóa hội thoại/bản nháp đang mở trong bộ nhớ để tránh ghi lại về sau); các cuộc trò chuyện đã lưu trước đó vẫn còn trên ổ đĩa và có thể truy cập hoặc xóa lại khi bật lại lịch sử. Tùy chọn này không kiểm soát việc lưu trữ phía nhà cung cấp. Chế độ ngoại tuyến là chính sách cấp ứng dụng, không phải tường lửa Windows; chế độ này không thể điều phối các ứng dụng khác hoặc đảm bảo không có lưu lượng nền phát sinh từ runtime bên thứ ba.

V-Notch cung cấp một mục **Quyền riêng tư** riêng biệt trong Cài đặt với các nút bật/tắt chi tiết giúp bạn chủ động cấu hình quyền riêng tư và hạn chế các kết nối mạng:

- **Spotlight AI:** Xóa hội thoại trong lịch sử AI và xóa khóa trong cài đặt Spotlight. Các thao tác này riêng biệt với xóa lịch sử khởi chạy. Dữ liệu phía nhà cung cấp và thu hồi khóa cần công cụ của nhà cung cấp (§5.6).
- **Chế độ hoàn toàn ngoại tuyến (`EnableLocalOnlyMode`):** Chặn các yêu cầu HTTP do ứng dụng quản lý, gồm cập nhật thủ công/tự động (`V-Notch-Updater`), kiểm tra tính toàn vẹn bản phát hành ở chế độ nền (`V-Notch-Integrity-Checker`), ảnh bìa/metadata, lời bài hát, phụ đề, Canvas, thời tiết, tải mô hình từ Hugging Face, tra cứu tỷ giá qua Frankfurter, tin nhắn AI và làm mới số dư. Chặn mở và đóng cửa sổ đăng nhập Spotify đang mở. Chặn mở liên kết trực tuyến qua ứng dụng. Yêu cầu và việc đọc phản hồi đang chạy nhận tín hiệu hủy khi thu hồi quyền. Không thể thu hồi dữ liệu đã gửi. Tính năng cục bộ và lựa chọn riêng vẫn được giữ. Đây là kiểm soát cấp ứng dụng, không phải tường lửa hệ điều hành: không bảo đảm chặn lưu lượng của Windows, ứng dụng khác hay kết nối nền tự phát của runtime/WebView; cần kiểm tra bản phát hành bằng công cụ theo dõi mạng. Xem §4.10 về phép đo tới cổng mạng và cấu hình DNS của Windows.
- **Tự động kiểm tra bản cập nhật mới (`AutoCheckUpdates`):** Bật/tắt kiểm tra định kỳ bản phát hành mới (`V-Notch-Updater`) và xác minh tính toàn vẹn mã băm tệp nhị phân (`V-Notch-Integrity-Checker`) trên GitHub Releases ở chế độ nền.
- **Tìm kiếm ảnh bìa album trực tuyến:** Bật/tắt tra cứu ảnh bìa từ YouTube, SoundCloud, Piped khi trình phát không có ảnh bìa nhúng.
- **Lời bài hát trực tuyến:** Bạn có thể bật hoặc tắt tra cứu và sắp xếp thứ tự ưu tiên các nguồn (§4.3).
- **Chấm thông báo quyền riêng tư:** Bật/tắt chấm màu cảnh báo sử dụng cảm biến phần cứng (Mic, Camera, Quay màn hình) trên notch nhỏ gọn.
- **Đọc URL trình duyệt để nhận diện phương tiện:** Bật/tắt Windows UI Automation quét thanh địa chỉ trình duyệt để nhận diện nguồn phát chính xác.
- **Ghi nhật ký chẩn đoán ra ổ đĩa (`EnableDiagnosticLogging`):** Bật/tắt việc ghi thông điệp gỡ lỗi vào tệp `vnotch-debug.log` và báo cáo lỗi chưa xử lý vào tệp `vnotch-crash.log` (kèm các bản xoay vòng `.old`) trên ổ đĩa cục bộ.
- **Lịch sử khởi chạy tìm kiếm Spotlight:** Bật/tắt lưu tần suất mở ứng dụng trong `spotlight-usage.json`.
- **Công cụ xóa dữ liệu:** Các nút một chạm để xóa sạch ngay lập tức lịch sử tìm kiếm Spotlight (`spotlight-usage.json`) và dọn dẹp toàn bộ tệp nhật ký chẩn đoán cùng báo cáo lỗi (`RuntimeLog.ClearLogAsync`, xóa cả `vnotch-debug.log`, `vnotch-crash.log` và các bản sao lưu `.old` tại `%APPDATA%\V-Notch\`, `AppContext.BaseDirectory`, và `%TEMP%\`).

---

## 9. Bảo mật

V-Notch hoạt động với quyền người dùng tiêu chuẩn và không yêu cầu quyền quản trị viên (Administrator) trong suốt quá trình hoạt động bình thường. Quyền quản trị viên chỉ được yêu cầu khi thực hiện cài đặt bản cập nhật mới (để chạy trình cài đặt). Các thông tin xác thực được mô tả (cookie `sp_dc` của Spotify, khóa YouTube API và khóa nhà cung cấp AI) được mã hóa bằng Windows DPAPI. Cập nhật trong ứng dụng từ phiên bản 1.9.2 trở đi bắt buộc xác minh manifest có chữ ký như mô tả tại Mục 4.1; cơ chế này không yêu cầu chứng chỉ Authenticode trả phí và không xác thực lần tải thủ công đầu tiên. Vì ứng dụng hoàn toàn là mã nguồn mở, bất kỳ ai cũng có thể tự do kiểm tra và đánh giá mã nguồn tại [github.com/w0otdev/V-Notch](https://github.com/w0otdev/V-Notch).

Mặc dù mã hóa DPAPI, xác minh manifest có chữ ký, và việc chạy với quyền người dùng tiêu chuẩn mang lại sự bảo vệ đáng kể, **không có phương thức lưu trữ cục bộ, mã hóa hoặc phân phối phần mềm nào có thể được đảm bảo an toàn tuyệt đối 100%.** Bạn xác nhận rằng việc sử dụng các tính năng lưu trữ, cập nhật và mạng của V-Notch là do bạn tự chịu rủi ro, phù hợp với các tuyên bố miễn trừ "NGUYÊN TRẠNG" và giới hạn trách nhiệm pháp lý trong Điều Khoản Dịch Vụ của chúng tôi.

---

## 10. Quyền riêng tư trẻ em

V-Notch là tiện ích desktop đa dụng và không hướng riêng tới trẻ em. Nhà phát triển không cố ý thu thập dữ liệu cá nhân từ trẻ em, không yêu cầu tạo tài khoản, và không bao gồm quảng cáo, lập hồ sơ (profiling), hay theo dõi hành vi dưới bất kỳ hình thức nào.

Vì V-Notch không có hệ thống tài khoản, ứng dụng **không có cơ chế kỹ thuật nào để xác minh độ tuổi người dùng.** Cha mẹ hoặc người giám hộ có trách nhiệm giám sát việc sử dụng V-Notch của trẻ vị thành niên thuộc quyền quản lý của mình, đặc biệt đối với các tính năng tùy chọn như xem trước camera và Spotify Canvas. Nếu bạn cho rằng một trẻ em đã cung cấp dữ liệu cá nhân theo cách không được mô tả trong Chính sách này (ví dụ, thông qua một GitHub Issue), vui lòng liên hệ với chúng tôi qua Mục 14 để chúng tôi xử lý.

---

## 11. Quyền riêng tư của bạn (GDPR, CCPA/CPRA & luật tương tự)

Vì V-Notch ưu tiên xử lý cục bộ và không yêu cầu tài khoản V-Notch, một số quyền có thể được thực hiện với dữ liệu cục bộ trên thiết bị. Điều này **không thay thế** các nghĩa vụ và quyền theo luật áp dụng, bao gồm GDPR/CCPA/CPRA hoặc Luật Bảo vệ dữ liệu cá nhân Việt Nam khi có áp dụng:

- Để **xem dữ liệu nào đang được lưu**, hãy xem Mục 5 (Lưu trữ dữ liệu cục bộ) và Mục 2 (Bảng tổng quan).
- Để **xóa dữ liệu cục bộ cụ thể**, dùng các công cụ xóa một chạm tại Mục 8 (lịch sử Spotlight, nhật ký chẩn đoán và báo cáo lỗi) hoặc chỉnh sửa/xóa từng mục trong `settings.json`.
- Để **xóa dữ liệu cục bộ do ứng dụng quản lý**, hãy ngắt kết nối Spotify trong Cài đặt (nếu có), thoát V-Notch, rồi xóa `%APPDATA%\V-Notch\`, `%LOCALAPPDATA%\V-Notch\`, thư mục cũ `%LOCALAPPDATA%\VNotch\` nếu còn và thư mục cài đặt. Bao gồm cả lịch sử chat cách ly và các bản giữ lại do xung đột di chuyển dữ liệu (Mục 5). Cần kiểm tra riêng thư mục tạm Windows, cache WebView/trình duyệt, bản sao lưu và dữ liệu đã đăng trên GitHub; thao tác này không bảo đảm xóa các bản sao bên ngoài. Thao tác xóa sẽ làm mất cấu hình.

Đối với phần dữ liệu giới hạn rời khỏi thiết bị của bạn để thực hiện một tính năng bạn đã bật (mô tả tại Mục 4), vai trò pháp lý của nhà phát triển và nhà cung cấp phải được xác định theo thực tế xử lý và luật áp dụng, không thể mặc nhiên kết luận mọi bên thứ ba là bên kiểm soát độc lập. Để thực hiện quyền đối với dữ liệu do các dịch vụ đó nắm giữ (ví dụ: một truy vấn tìm kiếm được cache bởi một instance front-end YouTube, hoặc một tra cứu dựa trên IP do `ipwho.is` thực hiện), vui lòng liên hệ trực tiếp với dịch vụ đó qua các liên kết tại Mục 4 ở trên.

Nếu bạn có yêu cầu về quyền riêng tư mà các công cụ cục bộ nêu trên không giải quyết được, bạn có thể liên hệ nhà phát triển qua GitHub Issues (Mục 14). Nhà phát triển có thể xử lý thông tin bạn tự gửi trong Issues hoặc trao đổi trực tiếp; phải xem xét yêu cầu theo nghĩa vụ luật định. Không thể xóa dữ liệu do dịch vụ độc lập nắm giữ chỉ bằng việc gỡ V-Notch.

---

## 12. Sử dụng quốc tế

V-Notch xử lý dữ liệu cục bộ trên thiết bị của bạn. Dữ liệu duy nhất đi qua mạng là dữ liệu yêu cầu chức năng giới hạn được mô tả trong Mục 4, gửi tới các dịch vụ bên thứ ba công khai, vốn có thể vận hành máy chủ ở nhiều quốc gia khác nhau. Truy vấn chức năng có thể truyền thông tin tới nhà cung cấp độc lập; nhà phát triển cũng có thể nhận dữ liệu cá nhân do bạn tự gửi qua GitHub Issues hoặc báo cáo bảo mật. Việc xử lý xuyên biên giới bởi bên thứ ba phụ thuộc hoạt động của họ và pháp luật áp dụng.

---

## 13. Thay đổi chính sách

Chính sách bảo mật này có thể được cập nhật định kỳ khi ứng dụng có thêm tính năng mới. Các thay đổi quan trọng sẽ được phản ánh chi tiết trong tài liệu này, trong changelog của ứng dụng, đồng thời cập nhật ngày hiệu lực và số phiên bản ở đầu tài liệu. Các thay đổi đáng kể sẽ được thông báo trước hoặc khi triển khai nếu khả thi; khi pháp luật yêu cầu sự đồng ý, việc tiếp tục sử dụng đơn thuần không được thay thế sự đồng ý hợp lệ. Có thể tra cứu bản cũ trong lịch sử Git.

**Ghi chú sửa đổi (09/10/2026):** sửa mô tả lịch sử Clipboard, đường dẫn lưu, dữ liệu không mã hóa/Personal, thời hạn lưu, các cờ loại trừ và cách quản lý/xóa dữ liệu. Bản trước đã bổ sung Spotlight AI cho bốn nhà cung cấp, phạm vi dữ liệu gửi, giới hạn thông tin usage, mã hóa khóa và lịch sử chat, đường dẫn lưu trữ, cách xóa dữ liệu và giới hạn các công tắc ngoại tuyến.

---

## 14. Liên hệ

Mọi câu hỏi hoặc yêu cầu liên quan đến dữ liệu có thể gửi qua Issues. **Issues là công khai: không đăng mật khẩu, cookie phiên, token, hồ sơ cá nhân hay thông tin nhạy cảm.** Với vấn đề bảo mật, chỉ sử dụng kênh riêng tư nếu đã xác minh có công bố trên repo/hồ sơ người duy trì. Liên hệ tại:  
[https://github.com/w0otdev/V-Notch/issues](https://github.com/w0otdev/V-Notch/issues)

<!-- Publication checklist: validate network behavior, settings toggles, log paths and local deletion against the exact release binary before publication. This comment is not a representation that verification has been completed. -->

### Bổ sung tùy chọn Privacy (03/10/2026)

Có công tắc riêng cho AI trực tuyến, phụ đề, Spotify Canvas/đăng nhập và thời tiết. Ngoại tuyến ưu tiên chặn mà không xóa lựa chọn riêng. Tắt **Lưu lịch sử chat AI** sẽ ngừng đọc/ghi lịch sử V-Notch. Đổi tùy chọn xóa hội thoại/bản nháp đang ở bộ nhớ để tránh lưu lại về sau; tệp lịch sử cũ được giữ. Bật lại để truy cập và xóa hội thoại đã lưu. Tùy chọn không kiểm soát lưu trữ riêng của nhà cung cấp.

### Dịch trực tiếp (bổ sung ngày 09/10/2026)

Dịch trực tiếp và Auto mặc định tắt. Khi bật và đã cài model, tính năng đọc vùng chọn của app đang ở phía trước qua Windows UI Automation sau khoảng nghỉ 300 ms. Bỏ qua ô mật khẩu; không chụp màn hình, OCR, chặn Enter toàn hệ thống hay theo dõi clipboard liên tục. Với app không cung cấp vùng chọn, phím tắt Shift hai lần có thể dùng fallback Copy mô tả bên dưới; **Dịch văn bản trong clipboard** vẫn có trong Settings. **Thay thế** kiểm tra lại vùng chọn còn đúng trước khi ghi vào ô chỉnh sửa; không gửi tin nhắn chat.

Nhận diện ngôn ngữ và dịch dùng model đã cài riêng và được chọn trong Settings. Văn bản gốc/bản dịch không gửi đến API AI, ghi vào nhật ký hay lưu thành lịch sử dịch. Mặc định cache tối đa 128 kết quả trong RAM trong 30 phút; model được giải phóng sau 5 phút không dịch. Cài đặt nâng cao cho phép thay đổi giới hạn, tắt cache hoặc giữ model trong RAM. Chuyển model xóa cache dịch. Đóng popup xóa văn bản đang hiển thị. Bộ nhớ hoán đổi, crash dump của hệ điều hành và lưu trữ của app khác nằm ngoài kiểm soát của tính năng.

Model không nằm trong bộ cài. Chỉ khi bấm **Tải model**, app mới kết nối HTTPS đến Hugging Face (`huggingface.co`, `*.huggingface.co`, `*.hf.co` tại `https://huggingface.co/{repo}/resolve/{rev}/{path}`). Nhà cung cấp nhận IP và metadata yêu cầu mạng thông thường, không nhận vùng văn bản bạn chọn. Phiên bản, kích thước và SHA-256 của tệp được cố định và xác minh cục bộ (§4.6). Chế độ chỉ nội bộ chặn tải; vẫn có thể nhập tệp offline. Model và phần tải dở lưu tại `%LOCALAPPDATA%\V-Notch\translation-models\<model-id>\`. **Xóa model** xóa các tệp model/phần tải dở đã biết.

**Copy** ghi bản dịch được yêu cầu vào clipboard Windows, kèm các cờ loại trừ khỏi theo dõi, lịch sử và đồng bộ cloud. Lịch sử Clipboard của V-Notch tôn trọng các cờ này; app khác có thể bỏ qua chúng và đọc/lưu văn bản. Lựa chọn ngôn ngữ và trạng thái bật/Auto được lưu cùng cấu hình thông thường.

Luồng đọc thử UI Automation tại nguồn sự kiện, phần tử đang focus và (khi nhấn phím tắt) phần tử dưới con trỏ, sau đó thử đọc vùng chọn từ ô Edit Windows gốc. Nhiều vùng chọn được ghép trong giới hạn 2.000 ký tự; thiếu tọa độ không làm mất văn bản hợp lệ. Khi người dùng nhấn Shift hai lần mà các bộ đọc chưa lấy được vùng chọn, app có thể gửi phím Copy đến app nguồn. Terminal được nhận diện dùng Ctrl+Insert thay cho Ctrl+C. Chỉ nội dung clipboard mới do tiến trình nguồn tạo cho yêu cầu này được dùng. App cố gắng khôi phục các định dạng clipboard cũ nếu chưa có lần copy mới; bỏ qua fallback nếu không sao lưu an toàn được clipboard. Bản sao tạm không được ghi vào lịch sử clipboard của V-Notch. Lịch sử Windows hoặc trình quản lý clipboard bên ngoài vẫn có thể nhận lần Copy do app nguồn tạo. Fallback không chạy tự động theo vùng chọn và không hỗ trợ Replace.
