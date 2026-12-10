# Báo cáo complexity / god module

Ngày: 2026-12-10 (Asia/Bangkok). Nhánh làm việc: `development`, theo chỉ dẫn mới của người dùng. Không push/deploy, không sửa lịch sử hay bỏ qua hook/CI.

## 1. Tóm tắt 5 dòng

1. Sửa riêng lỗi `TransformToAncestor` làm hai test desktop reveal fail; giữ nguyên các test cũ và thêm ba ca hồi quy.
2. Khóa hành vi catalog bằng 228 đầu vào được chụp từ implementation cũ, kèm kiểm tra payload, UTF-8 và enum/API.
3. Tách classifier Spotify thành hai hàm nhỏ, giữ nguyên thứ tự ưu tiên và xử lý `code` theo depth.
4. Chuyển catalog sang các private module theo trách nhiệm, giữ nguyên API công khai bằng facade/re-export.
5. Release build và lint theo lệnh CI đạt; 1.028 Rust test, 4.013 C# test pass, 6 skip, không có test fail; benchmark cuối chênh dưới 1% ở các estimate đã đo.

## 2. Nền, phạm vi và cách đo

Đã đọc `AGENTS.md`; không tìm thấy `CLAUDE.md` trong repo. Áp dụng quy tắc “Nhất quán thiết kế” của AGENTS. Dùng skill ponytail để giữ phạm vi nhỏ; không thêm dependency, layer hay framework. Mẫu module theo `rust/crates/vnotch-core/src/audio/sfx.rs` → `sfx_kernels.rs`; các hàm matching tiếp tục dùng `foundation/catalog_match.rs`. Tests theo integration test/fixture JSON của `tests/m01_golden_differential.rs` và `Tests/golden/m01-foundation`.

Baseline lịch sử: đầu lượt cũ là `00d648ba`, có sửa sẵn của tác vụ khác; checkout sau đó được chuyển về `development` và commit ngoài lượt này `2cd5490d`. Nhánh/worktree refactor cũ vẫn được giữ nguyên, không dùng cho lượt hiện tại. Lỗi nền được tái hiện trên `2cd5490d`; refactor chỉ bắt đầu sau khi commit sửa lỗi `b61c424e` qua toàn suite.

Hai lỗi cũ nằm ở `MainWindowDesktopRevealTests.DesktopProbeExcludesHostPaddingAndKeepsRestingBoundsDuringSlides` (island true/false). Content có thể đã layout nhưng chưa được template gắn vào visual tree của Window. Bản sửa chọn đúng ancestor: Window khi đã gắn, DesktopRevealRoot khi chưa gắn; chỉ trừ transform thuộc hệ tọa độ tương ứng. Không catch để che lỗi và không trả bounds giả. Ba test mới kiểm tra trước layout và sau gắn Window với margin, island offset, slide hai chiều.

Sau sửa lỗi: C# **4.011 pass, 6 skip, 0 fail**; Rust **1.019 pass**. Cả build Release và Clippy CI xanh. Bằng chứng: `artifacts/refactor-complexity/fix-baseline-*.log` và `dotnet-tests/fix-baseline.trx`.

Độ phức tạp đo bằng Clippy cognitive complexity; ngưỡng repo là 15. Lệnh CI `cargo clippy --workspace --all-targets --locked -- -D warnings` vốn xanh. Bật thêm cognitive complexity là phép đo riêng, không thay policy lint. Dùng cấu hình tạm ngưỡng 0 trong artifact để đọc số đo sau, không sửa `rust/clippy.toml`. Kích thước là dòng vật lý gồm comment/dòng trống; đếm hàm/struct bằng script đọc source, không coi số dòng là complexity. Không có tokei/scc trong PATH; C# và điểm đau/rủi ro là đánh giá thủ công, không gọi là Code Metrics.

### Ưu tiên ứng viên

| Ưu tiên | Ứng viên | Dấu hiệu trước | Đau / rủi ro (1–5) | Quyết định |
|---|---|---|---|---|
| 1 | `catalog::classify_spotify_key_short_relaxed` | 37 dòng, cognitive 16, nhiều guard match | 3 / 1 = 3 | Chọn: thuần, khóa được alias/precedence/depth |
| 2 | `foundation/catalog.rs` | 1.946 dòng; schema, traversal, ranking, payload và YouTube cùng file | 4 / 2 = 2 | Chọn: fixture deterministic và pattern module có sẵn |
| 3 | `clipboard/store.rs::ClipboardStore` | 3.609 dòng/file, 13 trường, 100 method impl trực tiếp | 5 / 4 = 1,25 | Hoãn: storage/crypto/retention cần characterization vòng đời riêng |
| 4 | `sys/m03/updater.rs::UpdaterHost` | 3.742 dòng/file, 15 trường, 22 method impl trực tiếp | 5 / 5 = 1 | Hoãn: HTTP/jobs/cancellation/installer verification; cần khóa hook và trạng thái lỗi |
| 5 | `Windows/SpotlightWindow.xaml.cs` | 3.495 dòng/file, UI/search/lifecycle | 5 / 5 = 1 | Hoãn: WPF/animation phụ thuộc desktop; chưa có characterization an toàn đủ phạm vi |

Chọn **2 mục**, không cố đủ 5. Các số ở ba mục hoãn là snapshot khảo sát ban đầu, không phải đo lại sau refactor. Số phương thức ClipboardStore/UpdaterHost không gồm Drop và hàm tự do. Trong catalog, khảo sát physical body không có hàm >50 dòng; điểm đau là classifier nhiều nhánh và module nhiều trách nhiệm. Không chọn thêm nhóm tham số để gom object vì không có nhu cầu phù hợp trong phần đã chọn.

Các ứng viên hàm bổ sung (đếm nesting thủ công ở snapshot trước): `append_artists` (catalog.rs:1600, 24 dòng, nesting 5, cognitive 9), `extract_cover_art` (:1338, 24 dòng, nesting 4, cognitive 5), `score_pathfinder_artists` (:1303, 34 dòng, nesting 4, cognitive 5). Chưa chọn giảm nesting trong lượt này vì cần giữ phạm vi nhỏ; chỉ di chuyển nguyên thân khi tách trách nhiệm. Không tuyên bố mọi hàm trong repo đã đạt nesting ≤3.

### Trước / sau

Helper `classify_spotify_key_2_to_4` theo đúng cách chia theo độ dài key của `classify_spotify_key_11_to_16` đã có; không thêm lookup framework hay đổi thứ tự nhánh.

| Mục | Dòng trước → sau | Hàm/method trước → sau | Trường struct trước → sau | Cognitive trước → sau |
|---|---:|---:|---:|---:|
| Classifier short relaxed | 37 → 33 (+ helper 10) | 1 → 2 | 0 → 0 | 16 → 11 (helper 7) |
| catalog.rs (facade) | 1946 → 158 | 131 → 6 | 91 → 0 | max 16 → 5 |
| catalog_spotify_fields.rs (tách từ catalog.rs) | — → 317 | — → 16 | — → 9 | — → max 11 |
| catalog_spotify.rs (tách từ catalog.rs) | — → 694 | — → 84 | — → 19 | — → max 7 |
| catalog_providers.rs (tách từ catalog.rs) | — → 484 | — → 12 | — → 46 | — → max 9 |
| catalog_pathfinder.rs (tách từ catalog.rs) | — → 287 | — → 13 | — → 0 | — → max 7 |
| catalog_model.rs (tách từ catalog.rs) | — → 86 | — → 1 | — → 17 | — → max 2 |
| Tổng catalog và các module con | 1946 → 2026 | 131 → 132 | 91 → 91 | max 16 → 11 |

Hàm/method là mọi khai báo `fn`, gồm hai test đã có và các serde visitor; trường struct là tổng trường có tên, không tính enum variants. Các cụm mới không tăng state: chuyển nguyên 91 trường sang đúng trách nhiệm. Số riêng của từng struct/method được liệt kê ở phần 3.

Không tách các serde visitor đang đệ quy cùng một giao thức thành nhiều tầng/callback chỉ để mọi file dưới 500 dòng. Module streaming còn dài nhưng chỉ làm parsing/traversal; classification/ranking và provider/Pathfinder đã ra ngoài. Tổng dòng có thể tăng do import và ranh giới module; không coi giảm tổng LOC là tiêu chí duy nhất.

## 3. Trách nhiệm và phụ thuộc

| Kiểu / nhóm trường | Trường (giữ nguyên) | Method impl (giữ nguyên) | Module sở hữu sau |
|---|---|---|---|
| `CatalogQuery` | `title`, `artist`, `album`, `target_ms`, `context_bytes`, `context_id` | — | `catalog_model.rs` |
| `CatalogSelection` | `text`, `key`, `id`, `api_code`, `score` | — | `catalog_model.rs` |
| `SpotifyStreamState` | `acc`, `api_code`, `scratch_norm`, `scratch_bytes` | — | `catalog_spotify.rs` |
| `TrackFieldAcc` | `id_rank`, `track_id_src`, `track_id_span`, `title_rank`, `title`, `artist_rank`, `artist`, `dur_rank`, `duration_ticks` | `new`, `record_id`, `record_title`, `record_artist`, `record_duration`, `score_into` | `catalog_spotify_fields.rs` |
| `SpotifyGenericSeed` | `depth`, `state` | `deserialize`, `expecting`, `visit_bool`, `visit_i64`, `visit_u64`, `visit_f64`, `visit_str`, `visit_unit`, `visit_none`, `visit_seq`, `visit_map` | `catalog_spotify.rs` |
| `OptStrOrChildSeed` | `depth`, `state` | `deserialize`, `expecting`, `visit_borrowed_str`, `visit_str`, `visit_string`, `visit_bool`, `visit_i64`, `visit_u64`, `visit_f64`, `visit_unit`, `visit_seq`, `visit_map` | `catalog_spotify.rs` |
| `OptI32OrChildSeed` | `depth`, `state` | `deserialize`, `expecting`, `visit_i64`, `visit_u64`, `visit_f64`, `visit_bool`, `visit_str`, `visit_unit`, `visit_seq`, `visit_map` | `catalog_spotify.rs` |
| `OptDurationNumOrChildSeed` | `depth`, `state` | `deserialize`, `expecting`, `visit_i64`, `visit_u64`, `visit_f64`, `visit_str`, `visit_bool`, `visit_unit`, `visit_seq`, `visit_map` | `catalog_spotify.rs` |
| `SingleArtistOrChildSeed` | `depth`, `state` | `deserialize`, `expecting`, `visit_borrowed_str`, `visit_str`, `visit_string`, `visit_bool`, `visit_i64`, `visit_u64`, `visit_f64`, `visit_unit`, `visit_seq`, `visit_map` | `catalog_spotify.rs` |
| `ArtistsCollectionSeed` | `depth`, `state` | `deserialize`, `expecting`, `visit_bool`, `visit_i64`, `visit_u64`, `visit_f64`, `visit_str`, `visit_unit`, `visit_seq`, `visit_map` | `catalog_spotify.rs` |
| `RecursiveNameSeed` | `rel_depth`, `depth`, `state` | `deserialize`, `expecting`, `visit_bool`, `visit_i64`, `visit_u64`, `visit_f64`, `visit_str`, `visit_unit`, `visit_seq`, `visit_map` | `catalog_spotify.rs` |
| `RelaxedAccumulator` | `best_text`, `best_key`, `best_score`, `expected_title`, `expected_artist`, `target_ms` | — | `catalog_model.rs` |
| `ItunesRoot` | `code`, `results` | — | `catalog_providers.rs` |
| `ItunesItem` | `track_name`, `artist_name`, `collection_name`, `track_time_millis`, `artwork_url100` | — | `catalog_providers.rs` |
| `DeezerContextRoot` | `data` | — | `catalog_providers.rs` |
| `DeezerItem` | `id`, `code`, `title`, `duration`, `album`, `contributors` | — | `catalog_providers.rs` |
| `DeezerAlbum` | `title`, `cover_xl`, `cover_big`, `cover_medium`, `cover` | — | `catalog_providers.rs` |
| `ArtistEntry` | `name`, `alias` | — | `catalog_providers.rs` |
| `NetEaseRoot` | `code`, `result` | — | `catalog_providers.rs` |
| `NetEaseResult` | `songs` | — | `catalog_providers.rs` |
| `NetEaseSong` | `id`, `name`, `dt`, `duration`, `ar`, `artists` | — | `catalog_providers.rs` |
| `KugouRoot` | `code`, `candidates` | — | `catalog_providers.rs` |
| `KugouCandidate` | `id`, `accesskey`, `song`, `singer`, `duration` | — | `catalog_providers.rs` |
| `QqRoot` | `code`, `data` | — | `catalog_providers.rs` |
| `QqData` | `song` | — | `catalog_providers.rs` |
| `QqSongContainer` | `list` | — | `catalog_providers.rs` |
| `QqSong` | `songmid`, `songname`, `name`, `singer`, `interval` | — | `catalog_providers.rs` |
| `BorrowedKeySeed` | — | `deserialize`, `expecting`, `visit_borrowed_str`, `visit_str`, `visit_string` | `catalog_spotify.rs` |
| `CatalogKind` | `SpotifyGeneric = 0`, `SpotifyPathfinderId = 1`, `ItunesArtists = 2`, `NetEaseId = 3`, `KugouKey = 4`, `QqSongMid = 5`, `DeezerArtists = 6`, `SpotifyPathfinderDisplay = 7` | `try_from` | `catalog_model.rs` |
| `SpotifyKeyMatch` | `Id(usize)`, `Title(usize)`, `ArtistDirect(usize)`, `ArtistSingle(usize)`, `Artists(usize)`, `Duration(usize, &'static str)`, `Code`, `Other` | — | `catalog_spotify_fields.rs` |

Các hàm tự do theo cụm trách nhiệm:

| Module | Hàm |
|---|---|
| `catalog_spotify_fields.rs` | `key_rank`, `match_loose_fast`, `find_relaxed_rank`, `classify_spotify_key`, `classify_spotify_key_short_relaxed`, `classify_spotify_key_2_to_4`, `classify_spotify_key_long_relaxed`, `classify_spotify_key_11_to_16`, `classify_is_other`, `scale_duration_num` |
| `catalog_spotify.rs` | `select_spotify_generic_stream`, `dispatch_spotify_field`, `dispatch_spotify_complex`, `dispatch_spotify_tail` |
| `catalog_providers.rs` | `strip_utf8_bom`, `parse_typed`, `album_bonus`, `select_itunes`, `select_deezer`, `score_deezer_source`, `append_artists`, `select_netease`, `select_kugou`, `score_kugou_candidate`, `select_qq`, `score_qq_song` |
| `catalog_pathfinder.rs` | `parse_value`, `get_relaxed`, `first_str_relaxed`, `select_relaxed_value`, `select_pathfinder_id`, `select_pathfinder_display`, `pathfinder_items`, `consider_pathfinder_id`, `consider_pathfinder_display`, `collect_pathfinder_artists`, `score_pathfinder_artists`, `extract_cover_art`, `extract_spotify_id_from_obj` |
| `catalog_model.rs` |  |
| `catalog.rs` | `catalog_select`, `youtube_extract_api_key`, `skip_json_ws`, `contains_persisted_query_not_found` |

Các trường đi theo đúng kiểu chứa chúng; không thêm trường state hay đổi layout/serde attribute. `CatalogKind` giữ 8 discriminant 0–7 và `TryFrom<i32>`. Các Visitor giữ nguyên method `expecting`, `visit_*`, `deserialize`; chúng thuộc trách nhiệm traversal, không thêm provider logic vào parser.

Trước:

```mermaid
flowchart LR
  FFI[FFI / lyrics / canvas / tests] --> Catalog[catalog.rs: API + models + providers + Pathfinder + streaming + ranking + YouTube]
  Catalog --> Match[catalog_match.rs]
  Catalog --> Serde[serde / serde_json]
```

Sau:

```mermaid
flowchart LR
  FFI[FFI / lyrics / canvas / tests] --> API[catalog.rs: validation / dispatch / YouTube API]
  API --> Model[catalog_model]
  API --> Providers[catalog_providers]
  API --> Pathfinder[catalog_pathfinder]
  API --> Streaming[catalog_spotify]
  Streaming --> Fields[catalog_spotify_fields]
  Streaming --> Model
  Fields --> Model
  Providers --> Model
  Pathfinder --> Model
  Providers --> Match[catalog_match]
  Pathfinder --> Match
  Streaming --> Match
  Fields --> Match
```

Model là leaf, không gọi lại facade/parser. Module xử lý không import facade; các cạnh nội bộ trên tạo DAG. Parent giữ API và chuyển từng nhánh dispatch sang implementation mới qua từng commit. Re-export `CatalogKind`, `CatalogQuery`, `CatalogSelection` vẫn ở đường cũ; không xóa facade vì đó là API công khai và callers vẫn dùng. `pub(super)` chỉ mở entry point/field cần dùng trong nội bộ catalog, không mở module thành public.

Khác với mẫu `sfx_kernels`: có model dùng chung và re-export vì catalog đã có public DTO; đây là yêu cầu tương thích, không phải tầng kiến trúc mới. Không đổi UI, localization, theme, networking hoặc lưu trữ.

## 4. Commit

- `b61c424e` — Sửa ancestor/translation của bounds desktop trước khi Window template gắn; thêm 3 ca hồi quy, giữ test cũ.
- `0a84b72d` — Khóa 188 trường hợp catalog cùng payload, UTF-8, enum/API trước refactor.
- `87207e27` — Khóa thêm 40 trường hợp Pathfinder ranking/artist/cover trước tách module.
- `ed534251` — Cho helper test trả Result để đáp ứng Clippy; không nới assertion hay sửa expected.
- `253303b1` — Extract helper key dài 2–4, giảm cognitive classifier 16 xuống 11.
- `b60d5a89` — Chuyển DTO và typed provider selection vào private sibling modules; giữ re-export công khai.
- `de9a90be` — Chuyển Pathfinder traversal/scoring vào module riêng, facade tiếp tục delegate.
- `75ae6057` — Tách streaming visitor khỏi field classification/ranking; giữ nguyên dữ liệu và API.
- `cc9576d6` — Giữ nhánh phân loại relaxed ngoài hot path bằng `#[inline(never)]`; xử lý mức chậm khoảng 2% đã đo sau tách hàm.

Commit báo cáo riêng dùng message `docs(refactor): record complexity refactor verification`; không ghi hash của chính nó vào nội dung commit.

`2cd5490d` và các commit ngoài phạm vi xuất hiện trong lúc làm việc không được tính là thành quả của lượt này. Không stage thay đổi độ sáng của tác vụ khác.

## 5. Kiểm chứng

| Mốc | Rust build / Clippy / rustfmt / tests | C# Release build + analyzer / scoped format / tests |
|---|---|---|
| Fix nền b61c424e | Pass / 1.019 test | Pass / 4.011 pass, 6 skip |
| Characterization và sửa lint helper | Pass sau sửa helper / 1.028 test | Pass / 35 test liên quan |
| Từng commit 253303b1, b60d5a89, de9a90be, 75ae6057 | Pass / 1.028 test | Pass / 35 test liên quan mỗi commit |
| Kiểm chứng toàn bộ trên 75ae6057 | Pass / 1.028 test | Pass / 4.013 pass, 6 skip, 0 fail |
| Sau commit giữ hot path cc9576d6, worktree cô lập | Pass / 1.028 test | Pass / 4.013 pass, 6 skip, 0 fail (4.019 tổng) |

Vòng full C# cuối trên cc9576d6 mất **10,9881 phút**. Build C# Release có **0 warning, 0 error**. Hai test từng fail và cả ba ca hồi quy mới đều pass trong vòng này. Native DLL trong output test khớp bản Release vừa build, SHA256: `712E6878C4B67D46C45BA923883047FE1029EEF303E4E65C370713BEB31C21D8`. Bằng chứng: `artifacts/refactor-complexity/hotpath-*.log`, TRX `dotnet-tests/hotpath.trx`.

Vòng full trước đó trên 75ae6057 mất 12,2537 phút; giữ nguyên log `final-*.log` và `dotnet-tests/final.trx`. Kết quả kiểm chứng sau commit tài liệu có log riêng `report-*.log` và được bàn giao trong chat; source production/test không đổi giữa vòng full cuối và commit báo cáo.

Đo complexity lại sau cc9576d6 vẫn cho classifier 11, helper 7; các maxima trong bảng trước/sau lấy từ `after-complexity.log`. Kiểm tra body, DAG và kích thước được chạy lại trên source cuối.

Characterization chụp **kết quả đầy đủ** (`text`, `key`, `id`, `api_code`, `score`) hoặc nguyên chuỗi lỗi, không chỉ so số lượng match. 188 ca chung bao phủ 8 schema, alias/chữ hoa, precedence, duplicate key, escaped JSON, root/nested code, tie, type edges, depth 0/1/23/24/25/26, context Deezer/BOM/malformed. 40 ca Pathfinder bổ sung title/type/artist mismatch, album preference, thứ tự nghệ sĩ, tie, cover width, thumbnail, alias và uppercase. Test biên kiểm tra 2 MiB chính xác/vượt giới hạn, empty, UTF-8 hỏng, thứ tự validation context và enum/serde. Capture helper tạm đã xóa, không commit; expected không sinh lại sau refactor.

### Hiệu năng: đo, xác nhận chênh lệch và xử lý

Benchmark có sẵn: `cargo bench --manifest-path rust/Cargo.toml -p vnotch-bench --bench m01_foundation --locked -- catalog_select_64k`. Payload Spotify 64.751 byte, query Rick Astley / Never Gonna Give You Up / 213.000 ms; 2 giây warm-up, 5 giây measurement, 100 samples mỗi lượt theo cấu hình repo.

Mẫu trước lưu bằng Criterion là [167,21; 167,49; 167,77] µs. Lượt sau đầu tiên [178,45; 179,67; 181,08] µs, Criterion báo +7,0345%; lượt ở worktree cô lập [172,46; 173,22; 174,05] µs báo +2,7152%. Không bỏ qua các cảnh báo này. Lượt repeat 172,12 µs ở checkout chung không dùng để kết luận refactor, vì checkout đã bị chuyển nhánh trước lúc build lại.

Harness chẩn đoán một tiến trình (60 vòng, 256 calls/batch, xoay thứ tự ba phiên bản, kiểm tra kết quả JSON bằng nhau) cho before 163,544 µs / classifier-only 162,599 µs / after 159,573 µs. Tuy nhiên codegen của harness khác executable chuẩn; kết quả đó không thay thế benchmark sản phẩm. Vì vậy tiếp tục dựng hai executable chuẩn từ cùng worktree và profile, chỉ thay source catalog trước/sau, rồi đo thứ tự B/A/A/B. Bản gốc dùng catalog ở `b61c424e`; source hiện tại được khôi phục đúng hash và làm mới mtime để Cargo không dùng nhầm fingerprint cũ. Không thay dependency hoặc cờ tối ưu của profile.

| Biến thể / phép thử | Median trước → sau (µs) | Mean trước → sau (µs) | Slope trước → sau (µs) | Kết quả |
|---|---:|---:|---:|---|
| Sau tách module (75ae6057) | 166.319 → 169.722 (2.046%) | 167.221 → 170.318 (1.852%) | 167.600 → 170.819 (1.921%) | Xác nhận chậm khoảng 2% |
| Thử 1: inline helper 2–4 | 165.661 → 171.237 (3.365%) | 167.358 → 172.772 (3.235%) | 166.781 → 172.054 (3.161%) | Không đạt; bỏ annotation thử nghiệm chưa commit |
| Thử 2: noinline short relaxed (giữ lại) | 166.079 → 165.914 (-0.100%) | 166.114 → 167.549 (0.864%) | 165.803 → 166.653 (0.513%) | Không còn chậm rõ rệt trên benchmark này |

Mỗi số trong bảng là trung bình của hai estimate cùng loại từ hai lần chạy độc lập của biến thể đó; không ghép toàn bộ samples thành một confidence interval giả. Các lượt noinline có 16% và 21% outlier, nên không tuyên bố nhanh hơn tuyệt đối. Sau điều chỉnh, cả median/mean/slope chênh dưới 1%; đây là giới hạn chứng cứ trên workload này, không phải bảo đảm mọi provider hoặc mọi cấu hình máy.

Giữ duy nhất `#[inline(never)]` trên classifier relaxed cùng comment giải thích hot path. Annotation này đã có mẫu ở `foundation/math.rs::snap_progress_spring` và `foundation/particles.rs::dust_spawn_particle`; không đánh dấu fallback là `cold` vì vẫn hỗ trợ các alias/casing hợp lệ. Hai lần thử kết thúc ở lần thứ hai, không đổi thuật toán, kết quả, API hay test.

Bằng chứng: `catalog-bench-before.log`, `catalog-bench-after.log`, `catalog-bench-isolated.log`, `catalog-production-{before,after,inline,noinline}-*.log`, `catalog-production-summary.json` và `production-criterion/` trong `artifacts/refactor-complexity/`. Executable đối chiếu cùng harness tạm chỉ là artifact local; không thêm vào source hoặc commit.

Đối chiếu body tự động chỉ bỏ whitespace và visibility nội bộ: **130 hàm cũ giữ nguyên signature/body**, ngoại trừ visibility nội bộ và trailing comma do rustfmt; classifier short relaxed được tách, thêm đúng một helper. Đây là kiểm tra văn bản hỗ trợ test, không phải chứng minh hình thức. Test cũ trước commit sửa lỗi không sửa nội dung. Các test characterization mới được mở rộng trước khi sửa production catalog, không nới assertion sau refactor.

### Lint/format nền và giới hạn

Formatter toàn solution có nợ nền: **9.747 diagnostic trên 140 file** (9.392 ENDOFLINE, 353 WHITESPACE, 2 CHARSET), thấy trước refactor. Không format hàng loạt. Build C# bật warnings-as-errors chạy analyzer của project; Clippy theo chuẩn CI; format C# kiểm tra hai file của bug fix và rustfmt kiểm tra catalog/test mới. Vì vậy không tuyên bố formatter toàn repo sạch. Log nền: `baseline-dotnet-format.log`.

Commit ngoài lượt này `d4aa4b61` thêm 4 Rust test và 2 C# test (brightness/translation build); không tính là thay đổi của lượt refactor. Checkout chung được chuyển khỏi development lúc 16:48:19 +07:00, sau build C# cuối lúc 16:42:45 và trong khi test assembly đã build đang chạy. Các commit refactor vẫn nguyên trên development. Kiểm chứng tiếp và commit báo cáo chuyển sang worktree riêng `C:/Users/w00t/.codex/worktrees/development-verification/V-Notch`; không checkout đè công việc khác. Các log cũ được sao chép nguyên văn, nên vẫn chứa đường dẫn D:/CodeShii/V-Notch. Output Criterion `target/criterion/` ở worktree cô lập được giữ local, không stage. Lệnh chuyển/dọn output bị kiểm tra tự động chặn với thông báo "blocked by policy"; đã dùng thao tác sao chép an toàn vào artifact báo cáo và giữ nguyên dữ liệu gốc.

## 6. Revert, bỏ qua và vấn đề ngoài phạm vi

- Không có commit refactor cần revert; lỗi Clippy ở helper characterization được sửa bằng Result trong commit test riêng. Compile lint từng gặp source brightness đang được tác vụ khác sửa dở; sau khi commit ngoài phạm vi hoàn tất, kiểm chứng lại xanh. Harness A/B ban đầu không compile do gọi helper pub(crate) từ crate khác; chuyển harness tạm sang core example và include nguyên source helper, không đổi visibility production hay thêm dependency. Checker body ban đầu báo lệch trailing comma của signature, đã sửa chính checker, không sửa code để né kiểm tra. Hiệu năng giảm khoảng 2% được xác nhận bằng executable thực; thử inline helper không đạt và đã bỏ trước commit. Lần thử thứ hai dùng noinline cho fallback đạt các số đo ghi trên, commit riêng cc9576d6; không cần revert refactor.
- Hoãn ClipboardStore, UpdaterHost và SpotlightWindow theo bảng ưu tiên. Không tự thêm pattern để cố tách chúng trong lượt này.
- Sáu test C# desktop/GPU skip theo điều kiện sẵn có (`Tests/DesktopTestAttributes.cs`); không sửa điều kiện để có kết quả xanh.
- Nợ format ngoài phạm vi: `Controls/AiUsageMotion.Entrance.cs:128`, `Controls/AiUsageTypography.cs:15` (WHITESPACE); `Tests/TranslationStoreAndIntegrityTests.cs:92` (ENDOFLINE); `Windows/SettingsWindow.AiSubscriptions.cs:1`, `Windows/SettingsWindow.Navigation.cs:1` (CHARSET). Vị trí theo log baseline, không sửa.
- Lỗi bounds desktop đã được người dùng nâng vào phạm vi sửa và nằm trong commit fix riêng; không trộn với refactor. Không xác nhận bug nghiệp vụ mới nào từ corpus chỉ vì kết quả có vẻ bất ngờ: giữ chính xác hành vi thực tế, không tự đổi scoring/parser.

## 7. Việc còn lại và tự đối chiếu hành vi

- Đợt sau: chọn một cụm ClipboardStore (ví dụ retention/index) và khóa lifecycle/persistence bằng test trước khi chuyển; không tách cả store trong một commit.
- Với UpdaterHost, bổ sung characterization cancellation/fallback/signature qua hook hiện có trước khi chọn cụm để tách. Spotlight cần fixture STA/desktop đủ an toàn.
- Xử lý nợ line ending/encoding/format trong nhiệm vụ riêng; không trộn với code refactor.
- Benchmark hiện có chỉ đại diện Spotify generic 64 KiB trên máy này, không chứng minh hiệu năng mọi provider hay UI.

Thay đổi hành vi nhìn thấy được: **chỉ bug fix được yêu cầu** — bounds desktop hoạt động trước khi visual tree gắn vào Window, không ném exception. Trong các commit refactor: **không ghi nhận thay đổi hành vi**; giữ validation order, schema, API công khai, lỗi, precedence, tie-breaking, duration conversion và depth. Không thêm dependency, không đổi test cũ để cho qua, không đổi dữ liệu/giao diện.
