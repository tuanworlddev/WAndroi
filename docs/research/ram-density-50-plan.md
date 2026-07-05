# Kế hoạch nghiên cứu — 50 máy Android trên một Mac 24 GB ("RAM-density-50")

**Ngày lập:** 2026-07-06 · **Máy:** Apple M5, 10 core, 24 GB RAM, macOS 26.5.1, APFS (579 GB trống)
**Branch:** `research/breakthrough-perf` · **Kỹ sư:** Claude (vòng lặp tự trị theo yêu cầu)
**Trạng thái:** ĐANG CHẠY — báo cáo kết quả tại `ram-density-50.md` (cập nhật sau mỗi vòng)

---

## 1. Bài toán & ngân sách

Hiện tại mỗi instance Lightweight (1536 MB alloc) chiếm **~1585 MB footprint host**
(footprint ≈ alloc + 49 MB — toàn bộ cấp phát bị "chạm" trong lúc boot).
50 máy × 1.585 GB = **79 GB ≫ 24 GB** → bất khả thi nếu không thay đổi cơ chế.

Ngân sách RAM thực tế trên máy 24 GB:

| Thành phần                                | Ước lượng              |
| ----------------------------------------- | ---------------------- |
| macOS + WindowServer + app WAndroid + adb | ~4 GB                  |
| Còn lại cho 50 VM                         | ~20 GB                 |
| **→ đích trung bình mỗi máy live-idle**   | **≤ 400 MB footprint** |

Định nghĩa 3 trạng thái máy (mô hình sản phẩm):

- **T1 parked** — suspend-to-disk (snapshot), 0 RAM, đánh thức ≤ 2 s (đã có sẵn, đo 0.9–5 s).
- **T2 live-idle** — VM đang chạy, adb/VNC trả lời ngay, không có tương tác. _Đây là cấp cần tối ưu._
- **T3 active** — người dùng đang thao tác (nhu cầu RAM thật, không nén được).

**Tiêu chí THÀNH CÔNG của nghiên cứu:**

1. **SC-A:** 50 máy ở T2 đồng thời trên máy này, tất cả trả lời `adb shell` và không đẩy hệ thống vào pressure-critical; **hoặc** nếu vật lý không cho phép: đo được **N_max** thực nghiệm + phân tích định lượng rào cản + demo hỗn hợp 50 máy (K live + phần còn lại T1 wake ≤ 2 s).
2. **SC-B:** footprint/máy T2 sau tối ưu **≤ 500 MB** (mục tiêu kéo dài: ≤ 400 MB) — đo được, lặp lại được.
3. **SC-C:** ROM tăng thêm mỗi máy ≤ ~2 GB (CoW delta + state file); I/O fsync ≥ 500 ops/s khi ≥ 10 VM cùng chạy.
4. **SC-D:** Báo cáo số liệu + kế hoạch tích hợp sản phẩm + cập nhật memory. Mọi con số đo LIVE trên máy này.

---

## 2. Nền tảng đã đo (2026-07-05, không đo lại)

| Sự kiện                             | Số liệu                                                             |
| ----------------------------------- | ------------------------------------------------------------------- |
| Footprint idle @2048 MB alloc       | 2096 MB (RSS 3121 MB)                                               |
| Footprint idle @1536 MB alloc       | 1585 MB                                                             |
| **State file snapshot @2048 alloc** | **503 MB** (≈ resident pages, KHÔNG phải alloc)                     |
| Restore snapshot → adb ready        | 739–947 ms (solo), ~4.7 s/máy khi 10 máy song song                  |
| Save snapshot                       | ~1.0 s (pause 5 ms + save 775 ms + freeze 0 ms)                     |
| clonefile rootfs 17 GB              | 0.2 ms, +0 KB (CoW)                                                 |
| `--disk-sync none`                  | fsync 108 → 1667 ops/s (15×)                                        |
| adb qua vsock                       | push 4.2×, không phụ thuộc DHCP                                     |
| **Balloon VZ**                      | **NGÕ CỤT** — guest nhả trang, host footprint không giảm (A/B 90 s) |
| Golden-snapshot fork N máy          | **BẤT KHẢ** — VZ khóa machine-id + MAC                              |
| Farm 10 máy @1536                   | 0/10 fail, suspend-all 9.3 s, restore-all 5.0 s                     |

Khoảng trống then chốt chưa ai đo: **footprint NGAY SAU restore** — state file 503 MB
nhưng footprint khi chạy 2096 MB. Nếu sau restore footprint ≈ state size (VZ chỉ fault
lại đúng các trang trong file) thì **save→restore = cơ chế thu hồi RAM thay balloon**.

## 3. Giả thuyết (mỗi cái có cách kiểm chứng riêng)

- **H1 — Sàn cấp phát:** Android 13 (Waydroid, không GApps) chạy ổn ở 1024/768 MB (+zram);
  footprint ≈ alloc + 49 MB → hạ alloc là đòn bẩy tuyến tính. _Kiểm chứng: E1._
- **H2 — Snapshot-cycle compaction:** footprint sau restore ≈ state-file size, và chỉ
  phình lại theo trang guest chạm. Chu trình save→stop→restore (~2–6 s) định kỳ ép
  footprint về mức resident thật → thay thế balloon trên VZ. _Kiểm chứng: E2._
- **H3 — Guest trim:** `drop_caches` + kill app cached + (MGLRU/DAMON nếu có) +
  zram swappiness cao TRƯỚC khi save → state file nhỏ hơn nhiều (đích ≤ 350 MB @1024).
  _Kiểm chứng: E2-trim, E3._
- **H4 — Host compressor hấp thụ:** khi Σalloc vượt RAM, macOS compressor + swap gánh
  phần idle; nhưng trang đã bị zram guest nén (entropy cao) sẽ nén kém trên host —
  có điểm cân bằng zram-guest vs compressor-host cần đo. _Kiểm chứng: E4 (vm_stat delta)._
- **H5 — ROM:** CoW clone + state file → mỗi máy chỉ tốn delta (~0.5–2 GB);
  50 máy ≤ ~60 GB. _Kiểm chứng: E5 (du thật + theo dõi phình)._
- **H6 — I/O ở mật độ:** `--disk-sync none` giữ fsync ≥ 500 ops/s khi ≥10 VM chạy.
  _Kiểm chứng: E5._

## 4. Thí nghiệm

Tất cả qua example mới `src-tauri/examples/ram_density_lab.rs` (tái dùng hạ tầng
farm_test/balloon_bench/fast_boot; đo bằng `/usr/bin/footprint` trên các process
`com.apple.Virtualization.VirtualMachine` + `vm_stat`/`sysctl vm.swapusage`/`memory_pressure -Q`).

- **E1 — floor:** boot 1 máy ở alloc ∈ {1024, 768, (512)}, xác minh boot_completed +
  `am start Settings` + screencap, đo footprint idle, meminfo/zram trong guest.
  PASS nếu boot ổn + thao tác được. Ghi lại sàn alloc khả dụng.
- **E2 — compact:** với alloc khả dụng: đo footprint trước save → save (đo state size)
  → stop → restore → đo footprint tại t = +10 s/+60 s/+300 s (creep) + poke.
  Biến thể **trim**: trước save chạy `sync; echo 3 > drop_caches` (+ `am kill-all`)
  qua adb-root (nếu Waydroid cho phép) — so state size & creep.
  PASS (H2 đúng) nếu footprint sau restore ≤ 60% footprint trước save.
- **E3 — guest/kernel knobs:** probe `/proc/config.gz`, `/sys/kernel/mm/lru_gen`;
  bật MGLRU + `vm.swappiness=180` + zram theo alloc; Android props lmk/dalvik nếu
  chỉnh được. Nếu kernel thiếu LRU_GEN/DAMON → rebuild kernel (script sẵn, ~5 phút/lần)
  thêm `LRU_GEN, LRU_GEN_ENABLED, DAMON, DAMON_SYSFS, DAMON_RECLAIM`. Đo lại E2.
- **E4 — ladder:** config tốt nhất; chuẩn bị N máy theo lô (boot 6 → verify → trim →
  save → stop — RAM không bao giờ vượt 6×F_boot), rồi **restore theo đợt 10** đến N ∈
  {10, 20, 30, 40, 50}. Ở mỗi nấc: Σfootprint, vm_stat (free/compressor/swap),
  pressure, latency `adb shell echo` trên mẫu 5 máy, burst test 3 máy active.
  **Governor an toàn:** DỪNG scale nếu free < 10% hoặc swap dùng > 12 GB hoặc
  pressure ≠ normal quá 60 s — ghi N_max rồi teardown về mức an toàn.
- **E5 — ROM/I-O:** `du` delta mỗi máy (rootfs CoW + state + snapshot-disk) ở N máy;
  fsync ops/s trong 1 guest khi 10 máy chạy (so với 1667 solo); thử
  `VZDiskImageCachingMode=uncached` nếu còn thời gian (tránh double-cache host).

## 5. Vòng lặp thử nghiệm (điều kiện dừng: SC-A..D đạt, hoặc chứng minh trần vật lý)

- **V1 = E1 + E2** → chọn (alloc*, có/không trim, chu kỳ compaction).
  - Nếu 768 fail → dùng 1024; nếu H2 sai (footprint sau restore ≈ trước) → chuyển
    chiến lược sang "T1-nhiều + T2-ít" và tính lại đích SC-A theo hỗn hợp.
- **V2 = E3 + E5** → tinh chỉnh để state ≤ 350–400 MB; quyết định có rebuild kernel không.
- **V3 = E4 ladder** → 10→20→30→40→50. Fail ở nấc nào → quay lại knob liên quan
  (state to quá → V2; creep nhanh → chu kỳ compaction ngắn hơn/quiesce supervisor;
  CPU nghẽn → giảm vCPU/instance, giãn supervisor loop).
- Mỗi vòng ghi kết quả vào `ram-density-50.md` ngay khi có số.

## 6. Hướng "driver / giao tiếp mới" (đánh giá trong báo cáo)

1. **Kênh exec guest qua vsock** (mới): `socat VSOCK-LISTEN:5959 EXEC:/bin/sh` trong
   android-start.sh → host điều khiển lớp Debian (drop_caches, sysctl, resync clock —
   thay thế "vsock control agent" đã thiết kế mà chưa xây). Lưu ý bảo mật: chỉ bật khi
   host yêu cầu, vsock vốn host-only.
2. **VZ gap:** SDK macOS 26 CHỈ có traditional balloon — không virtio-mem, không
   free-page-reporting (đã xác nhận bằng grep headers). Ghi nhận + theo dõi WWDC.
3. **Hypervisor thay thế:** libkrun/krunkit, QEMU-HVF — desk research đang chạy
   (agent nền) về madvise/F_REPORTING trên Darwin. Chỉ là phương án chiến lược dài hạn.
4. **Kernel guest:** MGLRU (`LRU_GEN`), `DAMON_RECLAIM` — reclaim chủ động trong guest
   để GIẢM RESIDENT SET trước save (không tự trả RAM cho host được, nhưng nhân hiệu quả H2).
5. **ROM dài hạn:** tách base read-only dùng chung (ext4 ro / EROFS) + overlay ghi
   riêng mỗi máy (OVERLAY_FS=y sẵn) → delta ROM/máy nhỏ + host page-cache dùng chung.
   Thiết kế trong báo cáo; prototype nếu còn thời gian.
6. **Supervisor quiesce:** vòng lặp 10 s trong guest (waydroid shell spawn liên tục)
   là nguồn creep + CPU ở mật độ cao → chế độ giãn nhịp khi idle (60 s+) điều khiển
   qua kênh vsock exec.

## 7. Sản phẩm bàn giao

- `docs/research/ram-density-50.md` — báo cáo số liệu + phân tích + kiến trúc đề xuất.
- `src-tauri/examples/ram_density_lab.rs` — harness đo, chạy lại được.
- Kế hoạch tích hợp sản phẩm (P-list xếp hạng) trong báo cáo.
- Cập nhật memory (`breakthrough-perf-research` hoặc file mới `ram-density-50`).
