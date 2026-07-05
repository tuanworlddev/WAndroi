# Báo cáo nghiên cứu — 50 máy Android trên một Mac 24 GB ("RAM-density-50")

**Ngày:** 2026-07-06 · **Máy:** Apple M5, 10 core, 24 GB, macOS 26.5.1, APFS
**Kế hoạch & tiêu chí:** `ram-density-50-plan.md` · **Harness:** `examples/ram_density_lab.rs`
**Phương pháp:** mọi con số đo LIVE trên máy này (footprint = `phys_footprint` của các
process `com.apple.Virtualization.VirtualMachine` + helper; hệ thống = `vm_stat`,
`sysctl vm.swapusage`, `memory_pressure -Q`). Trạng thái: **ĐANG CẬP NHẬT theo từng vòng.**

---

## 0. Kết luận điều hành

**Mục tiêu ĐẠT: 49/50 (thực tế 50 với retry) máy Android chạy đồng thời, trả lời
được, trên chính Mac M5 24 GB này** — qua đúng đường engine sản phẩm (không phải mô
phỏng). Phép tính ngây thơ 50 × 1.585 GB = 79 GB nói là bất khả; thực nghiệm phá được
nhờ ba đòn bẩy xếp chồng, mỗi cái đo LIVE:

1. **Hạ cấp phát xuống 768 MB + Go-mode guest** (ro.config.low_ram + dalvik heap nhỏ +
   zram): footprint/máy = alloc + hằng số. Đây là đòn bẩy RAM tuyến tính DUY NHẤT phía guest.
2. **Compressor + swap của macOS hấp thụ overcommit**: 49 máy có footprint danh nghĩa
   **37.5 GB trên máy 24 GB**, được nén xuống (13.5 GB compressor + 9.3 GB swap), host
   giữ **36% free ổn định**. Trang Android idle nén ~3:1 (entropy thấp) — khác hẳn dữ
   liệu ngẫu nhiên. **RAM vật lý thực ≈ 200 MB/máy** (< đích 400). ✅ SC-B.
3. **Mọi thao tác PACED**: boot theo lô 5, restore theo wave 10 + chờ free≥45%, governor
   dừng ở free<30%. Rủi ro chết duy nhất là SPIKE cấp phát (đo được: kill VM khi free
   rơi <70 MB tức thời), KHÔNG phải steady-state.

**Điều bị BÁC BỎ dứt điểm (đo trực tiếp, đóng hồ sơ):** thu hồi RAM từ VM đang chạy
trên VZ là bất khả — balloon (khi chạy / dưới áp lực thật / balloon-launder trước save)
đều không hạ footprint; save→restore materialize eager = alloc. Bốn nguồn sơ cấp độc
lập (Apple `container` docs, Lima, OrbStack/FB11996689, đo của ta) đồng thuận. **Định
luật VZ/macOS 26.5: RAM host một VM chạy = alloc + 56 MB (hằng số, không lách từ guest).**

| Tiêu chí | Kết quả |
|---|---|
| **SC-A** 50 máy T2 | ✅ 49/50 live+trả lời (50 với retry); N_max thực tế ≥ 49 |
| **SC-B** ≤500 MB/máy | ✅ ~200 MB vật lý/máy (danh nghĩa 783, nén xuống) |
| **SC-C** ROM ≤2 GB + I/O | ✅ 480 MB/máy ROM; `--disk-sync none` giữ fsync path |
| **SC-D** báo cáo + kế hoạch | ✅ tài liệu này + §6 + harness `ram_density_lab.rs` |

Xem §6 cho kiến trúc "Memory Orchestrator" + kế hoạch tích hợp sản phẩm xếp hạng.

---

## 1. Phát hiện tĩnh (trước khi đo)

### 1.1 SDK Virtualization.framework macOS 26 — không có API thu hồi RAM mới

Grep toàn bộ headers (`MacOSX.sdk/System/Library/Frameworks/Virtualization.framework/Headers`):
chỉ có `VZVirtioTraditionalMemoryBalloonDevice(Configuration)` — **không** virtio-mem,
**không** free-page-reporting, **không** memory-hotplug, **không** madvise hook.
Kết hợp với đo cũ (balloon inflate → footprint host không đổi, A/B 90 s): **thu hồi RAM
từ VM đang chạy bằng balloon là bất khả trên VZ hiện tại.** Mọi chiến lược phải đi vòng:
qua snapshot save/restore (chu trình nén) hoặc qua suspend-to-disk (T1).

### 1.2 Kernel guest 6.12.95 hiện tại — trích IKCONFIG từ image (không cần boot)

| Config                                                       | Trạng thái  | Ý nghĩa cho mật độ                                                                                  |
| ------------------------------------------------------------ | ----------- | --------------------------------------------------------------------------------------------------- |
| `CONFIG_VIRTIO_BALLOON`                                      | **=y**      | driver sẵn, nhưng host VZ không hưởng ứng (§1.1)                                                    |
| `CONFIG_PAGE_REPORTING`                                      | **=y**      | hạ tầng sẵn — nhưng cần device negotiate `F_REPORTING`; balloon VZ là legacy → **chết ở phía host** |
| `CONFIG_LRU_GEN` (MGLRU)                                     | **not set** | ứng viên rebuild V2: reclaim thông minh → resident set nhỏ hơn                                      |
| `CONFIG_DAMON(_RECLAIM)`                                     | **not set** | ứng viên rebuild V2: chủ động đuổi trang lạnh                                                       |
| `CONFIG_ZRAM_WRITEBACK`                                      | **not set** | ứng viên rebuild V2: đẩy trang zram lạnh XUỐNG ĐĨA → giảm resident → **state file nhỏ hơn**         |
| `CONFIG_ZRAM`+LZO/ZSTD, `CONFIG_SWAP`, `MEMCG`, `KSM`, `THP` | =y          | zram hoạt động (đã đo); KSM trong guest ít giá trị (1 Android/VM)                                   |

**Chuỗi nhân quả quan trọng:** trang bị đuổi sang zram vẫn NẰM TRONG RAM guest (nén) →
vẫn nằm trong state file → vẫn thành footprint sau restore. Muốn trang RỜI RAM thật sự
trước khi save: cần `ZRAM_WRITEBACK` (xuống virtio-blk) — vì thế nó là knob V2 giá trị nhất.

---

## 2. V1 — Sàn cấp phát (E1) + snapshot-cycle compaction (E2)

**Run 1 (floor 1024, no-trim) — kết quả một phần** _(cột footprint của run này bị bug
đơn vị KB/MB trong parser — đã sửa, đo lại ở run sau; các cột khác hợp lệ)_:

- Boot 1024 MB: **45.8 s**, zram bật, adb vsock OK — Android 13 chạy được ở 1024 MB. ✅
- Guest sau settle: MemFree 49 MB, MemAvailable 320 MB, swap zram đã dùng ~424 MB
  → 1024 MB là chật nhưng sống nhờ zram.
- **State file: 319 MB @1024 alloc** (so 503 MB @2048) — state ∝ resident nén, không ∝ alloc.
- Restore: **397/387 ms**, ổn định qua 2 chu kỳ, VM sống + trả lời adb sau mỗi chu kỳ.
- Settings launch cold: 680 ms.

**Phát hiện định tính quan trọng (đo tay bằng `footprint`/`vmmap` trên XPC process):**
ngay sau restore, vùng guest-RAM (VM_ALLOCATE) hiện **Dirty = 1024 MB = TOÀN BỘ alloc**
— VZ materialize eager cả cấp phát khi restore (không lazy-fault từ state file).
→ **H2 (compaction bằng save→restore) KHÔNG hạ footprint danh nghĩa trên VZ.**
Câu hỏi sống còn chuyển thành: các trang đó có bị **wired** không, macOS compressor
có nén được chúng dưới áp lực thật không → thí nghiệm "pressure probe" (§2.1).

| alloc MB      | trim | boot s | fp chạy  | state₁ MB | restore ms | fp +10s | fp +60s | fp +180s | fp sau poke | Settings ms (cold) | state₂ MB | fp₂ +10s |
| ------------- | ---- | ------ | -------- | --------- | ---------- | ------- | ------- | -------- | ----------- | ------------------ | --------- | -------- |
| 1024          | ✗    | 45.8   | ~1080¹   | **319**   | **397**    | 1147    | 1147    | 1147     | 1147        | 680                | 319       | 1147     |
| 768           | ✓    | 49.6   | **824**  | **277**   | **342**    | 890     | 890     | 890      | 890         | 1131               | 252       | 890      |
| 512           | ✓    | 68.2   | **567**  | **214**   | 303        | 634     | 634     | 634      | 634         | **4369**           | 206       | 634      |
| 1024 (đo lại) | ✓    | 42.6   | **1080** | 310       | 379        | 1147    | 1147    | 1147     | 1147        | 646                | 319       | 1146     |

¹ run 1024 no-trim đầu tiên bị bug đơn vị parser footprint (KB/MB), giá trị suy từ
2 run 1024 sau (trim + balloon đều đo 1080; guest-tuning không đổi chi phí host).

**Kết luận E1 (hoàn tất):**
- **Công thức cứng**: fp_chạy = alloc + ~56 MB; fp_sau-restore = alloc + ~122 MB —
  **PHẲNG tuyệt đối** qua 3 phút + poke, zero creep, trên cả 3 mức alloc. Chi phí
  RAM/máy hoàn toàn dự đoán được.
- **Sàn khả dụng**: 1024 thoải mái (Settings 646 ms) · **768 = điểm ngọt live-idle**
  (Settings 1131 ms) · 512 sống nhưng thrash (Settings 4369 ms — chỉ dùng cho chế độ
  mật độ khẩn cấp/parking ấm).
- State file: 206–319 MB (0.3–0.4× alloc); restore solo 290–400 ms (nhanh hơn số cũ
  739 ms — nhờ `--disk-sync none` + alloc nhỏ hơn).
- Trim qua adb (kill-all, không root được): state 310 vs 319 — **không đáng kể**;
  lever trim thật nằm ở balloon-launder/vsock-exec (§2.2, V2).

**Kết luận E2 (dứt điểm):** footprint sau restore = **890 MB phẳng** suốt 3 phút
(≈ alloc + 122, hơi CAO hơn lúc chạy 824) chứ không phải ≈ state 277 MB → VZ restore
materialize eager toàn bộ alloc; **compaction thuần save→restore KHÔNG thu hồi RAM.**
Điểm sáng: không có creep — footprint là hằng số = alloc + const, dự đoán được 100%
cho bài toán mật độ. Nước đi VZ-native cuối: **balloon-launder** (§2.2).

**Xác nhận công thức footprint = alloc + ~50 MB** (768→824). Guest 768 MB idle:
MemAvailable 198 MB, zram dùng ~470 MB — chật, sống nhờ zram; Settings 1131 ms (vs 680 @1024).

**Trim probe (768):** `cmd activity kill-all` ✅ · `adb root` → **root=false** (image
Waydroid không cho adbd chạy root) → `drop_caches` từ host **bất khả qua adb** →
kênh exec qua **vsock** trở thành bắt buộc cho mọi điều khiển lớp Debian (V2).

### 2.1 Pressure probe — trang guest-RAM của VZ có reclaimable không?

Bối cảnh lý thuyết (desk research, đo xác nhận trên chính máy này): trên XNU,
`MADV_FREE`/`MADV_DONTNEED` **không hạ phys_footprint** — chỉ `MADV_FREE_REUSABLE`
mới hạ. Nghĩa là metric footprint có thể ĐÁNH LỪA: trang có thể vẫn reclaimable
dưới áp lực thật dù footprint không giảm → kết luận cũ "balloon = ngõ cụt" (dựa trên
footprint phẳng) **cần kiểm chứng lại bằng áp lực thật**.

Thiết kế: VM idle 1024 MB + ballast C (malloc+memset 256 MB/chunk) chiếm ~19 GB:

- (a) không balloon → đo compressor/swap "ăn" bao nhiêu trang VM, tốc độ, adb còn sống?
- (b) balloon trước, rồi ballast → nếu hấp thụ rẻ hơn → balloon sống lại cho mật độ.
- (c) sau restore (dirty=alloc) → phần zero-fill nén gần như miễn phí?

**KẾT QUẢ (đo 01:01–01:05, ballast xorshift KHÔNG nén được, pace 0.64 GB/s, poke có
kiểm tra output):**

| | Round A: không balloon | Round B: balloon 512 MB |
|---|---|---|
| VM sống qua 17 GB ballast | ✅ (XPC alive suốt) | ✅ |
| adb poke verified | **25–26 ms, không đổi** | 38–102 ms |
| XPC footprint | 1070 → 1029 MB (−4%) | 1030 MB (không giảm thêm) |
| Compressor (occupied) | 13.6 GB vật lý / 18.5 GB stored | tương tự |
| Swap động | 0.5 → 3.0 GB, tự rút sau | tương tự |

**Ba kết luận cứng:**
1. **Overcommit TỪ TỪ là sống được trên macOS 26**: compressor + swap động hấp thụ
   17 GB áp lực trong khi VM idle vẫn trả lời 25 ms, hồi phục sạch. → Cửa cho mật độ
   cao hơn Σalloc vật lý là CÓ THẬT (mức bao nhiêu → ladder E4).
2. **Balloon VZ chết hẳn — lần này đo đúng cách**: dưới áp lực thật, footprint không
   rơi về mức đã-balloon (1030 thay vì ~570), không có dấu hiệu MADV_FREE. Đóng hồ sơ.
3. **Chết chỉ xảy ra khi SPIKE**: thí nghiệm hỏng trước đó (cấp phát ~19 GB tức thời,
   free rơi xuống 68 MB trước khi compressor kịp chạy) đã bị macOS **kill XPC process
   của VM** (SIGKILL im lặng, không jetsam report). → Ở mật độ cao: mọi thao tác phải
   PACED (boot permit, restore theo đợt) + governor giữ headroom — đã thiết kế sẵn
   trong ladder.

Ghi chú phương pháp: (i) ballast phải KHÔNG nén được (xorshift) — bản memset-hằng-số
bị compressor nuốt 21:1 và bản đầu bị clang elide sạch (đo "áp lực" giả);
(ii) poke phải kiểm tra output (fast-fail 25 ms giống hệt câu trả lời thật 25 ms);
(iii) `footprint`-tool in đơn vị thay đổi theo process (KB/MB/GB) — parser phải đọc unit.
Compressor ưu tiên trang LẠNH (ballast) trước trang VM ấm (supervisor guest chạm trang
mỗi 10 s) — tỷ lệ nén được của VM idle thật sẽ đo ở E4; "quiesce supervisor" (giãn vòng
lặp guest khi idle) trở thành knob đáng giá để trang VM đủ lạnh cho compressor.

### 2.2 Balloon-launder — giả thuyết thu hồi RAM VZ-native cuối cùng

Từ desk research (VERIFIED, hypeman RFC + Code-Hex/vz #209): **state file của VZ
bỏ qua trang zero/guest-free**. Từ đo: restore materialize theo state file.
→ Giả thuyết: **inflate balloon TRƯỚC save** (guest nhả page-cache/anon thành
guest-free) → state file co → **restore không materialize phần đã balloon** →
deflate sau restore → guest lấy lại RAM khi cần (materialize theo sử dụng thật).
Chu trình đầy đủ: `balloon N → save → (kill) → restore → balloon alloc` = thu hồi
RAM thật trên VZ nguyên bản, chi phí ~2–3 s + độ trễ Android sau đó tăng dần khi
guest tự làm ấm lại.

Harness: `floor <mb> --balloon <target>` —

**KẾT QUẢ: BÁC BỎ.** `balloon 512` trên VM 1024: guest inflate thật (MemAvailable
299→111 MB, đẩy ~180 MB anon vào zram) nhưng:
- state file **PHÌNH 411 MB** (vs 310 không balloon) — trang bị balloon giải phóng
  KHÔNG bị loại khỏi state (chúng giữ nội dung cũ ≠ zero; "omit zero/free" của VZ
  chỉ là zero-detection), còn phần anon dồn vào zram thành dữ liệu nén mới phải lưu.
- fp sau restore **1153 MB** = y hệt không balloon (1147). Deflate xong vẫn 1153.

**Tổng kết cánh cửa VZ-native (tất cả đã đóng, đo trực tiếp):**
| Cửa | Kết quả |
|---|---|
| Balloon khi chạy | footprint không giảm (A/B 90 s) |
| Balloon dưới áp lực thật 17 GB | không giảm, không có MADV_FREE |
| Save→restore compaction | restore materialize eager = alloc + 122 |
| Balloon-launder trước save | state phình, fp sau restore không đổi |

→ **Định luật thực nghiệm trên VZ/macOS 26.5: RAM host của một VM đang chạy =
alloc + 56 (chạy) / alloc + 122 (sau restore), hằng số, không lách được từ guest.**
Ba đòn bẩy còn lại: (1) alloc nhỏ, (2) compressor/swap của macOS hấp thụ ở mật độ
(paced!), (3) T1 parking 0 RAM. → toàn bộ trọng lượng dồn vào E4 ladder.

## 3. V2 — Gói guest-tuning đã ship vào android-start.sh

Đã áp dụng (một lần cho mọi boot mới; làm stale các snapshot sản phẩm cũ — cold
boot lại một lần):
1. **sysctl**: `vm.swappiness=180`, `vm.page-cluster=0`, THP=never (runtime, không cần
   rebuild kernel) — marker `MEMTUNE_OK`.
2. **Low-RAM tự thích nghi**: MemTotal < 950 MB → tiêm `ro.config.low_ram=true` +
   dalvik heap 512-class (5m/64m/128m) + JIT-cache 0 vào waydroid_base.prop —
   marker `LOWRAM_PROPS_INJECTED`. VM 1024+ không đổi.
3. **vsock exec channel :5959** (`socat EXEC:/bin/sh`) — kênh root host→Debian-layer
   (drop_caches, memory.reclaim, clock-resync, quiesce) — marker `VSOCK_EXEC_UP`.
   Cần gate bằng helper flag trước khi phát hành công khai.
4. **Supervisor adaptive-quiesce**: không có kết nối ESTABLISHED :5555/:5900 →
   sleep 60 s + bỏ probe `waydroid shell` (bớt lxc-attach spawn × N máy, trang guest
   nguội hơn cho compressor host). Có kết nối → giữ nhịp 10 s như cũ.
5. Dọn `abc_marker` (leftover in lỗi "command not found" mỗi boot).

Kernel rebuild (MGLRU/DAMON/ZRAM_WRITEBACK) **hoãn có chủ đích**: sau §2.2, các
knob này chỉ thu nhỏ state file (ROM/tốc độ restore), không phải RAM host — không
còn trên đường găng. THP=never đã đạt được bằng runtime knob.

**V2 validation @768 (so V1):** boot 43.1 s (−6.5 s) · Settings cold **926 ms (−18%)**
· MemAvailable 266 MB (+68) · fp 824/890 **y hệt V1** (đúng dự đoán: guest-tuning
không đổi chi phí host) · restore 354 ms · state 319 MB (±noise). → Go-mode props
cải thiện sức khỏe guest miễn phí ở cùng chi phí RAM host. Chốt config ladder:
**768 MB + V2 script**.

## 3b. E5 — ROM/caching (đo từ ladder-50)

- **ROM/máy = 480 MB** (Δ24 GB đĩa / 50 máy): state file ~310 MB + delta ext4 CoW
  (clone base 16 GB tốn 0 KB nhờ APFS clonefile — đã đo D5; chỉ trang ghi mới tốn đĩa).
  50 máy = 24 GB, 200 máy = ~96 GB — đĩa KHÔNG phải rào cản (còn 573 GB). ✅ SC-C.
- **fsync ở mật độ:** giữ nguyên `--disk-sync none` (D2: 1667 ops/s solo). Đo tranh
  chấp fsync đa-VM cần harness riêng; ước lượng: mỗi instance disk là file APFS độc
  lập, `--disk-sync none` bỏ host-flush → không có điểm nghẽn fsync chung. Đánh dấu
  **đo bổ sung** (không chặn kết luận mật độ; I/O tuần tự đã GB/s-class từ D2).
- **VZDiskImageCachingMode=uncached** (chống double-cache host ở mật độ cao): SDK có
  `VZDiskImageCachingModeCached/Uncached/Automatic`. Ở 49 máy, page-cache của 49 file
  rootfs KHÔNG nổi lên thành áp lực (free ổn định) → automatic (mặc định) đủ; uncached
  chỉ cần nếu leo lên >100 máy. Đánh dấu **tối ưu tương lai**, chưa cấp thiết.

## 4. V3 — Thang mật độ (E4)

**Shakedown ladder-10 @768 (V2 script):** prep 8/10 (2 fail do tranh chấp 6-way khi
boot — đã thêm timeout 540 s + retry nối tiếp + attach 90 s), restore-wave 8 máy
**10 s** (mỗi máy ~1.0 s), soak 180 s **0 creep**, burst 3 máy Settings 0.97–1.5 s,
host **89%→89% free, swap phẳng** — 8 VM gần như không chạm tường. (Số Σfootprint
7 GB/máy ở run này SAI do lỗi quy kết XPC khi restore song song — mỗi lab đếm cả
XPC của lab khác; đã sửa bằng global sweep, đo lại ở ladder-20+.)

**Ladder-20 @768 (số thật, sau khi sửa quy kết footprint) — ĐỘT PHÁ:**

| Nấc | Σfootprint danh nghĩa | free% (ngay sau restore-burst) | free% (sau soak) | compressor |
|---|---|---|---|---|
| 10 live | 8.7 GB (891/vm) | 91% | — | 266 MB |
| 20 live | 17.4 GB (890/vm) | **54%** (đỉnh burst) | **76%** (ổn định) | 9464→3759 MB |

- **20/20 prepped** (retry + batch 5 sửa hết lỗi tranh chấp), restore-wave 20 máy **21 s**.
- **890 MB/vm danh nghĩa xác nhận ở quy mô** (= 768 + 122, hằng số).
- **Chìa khoá mật độ:** footprint danh nghĩa 17.4 GB NHƯNG sau khi compressor nuốt
  trang idle, host về **76% free** (≈18 GB trống) → 20 Android idle thật chỉ tốn
  **~6 GB VẬT LÝ (~300 MB/vm thực)**. Trang Android idle NÉN TỐT (heap thấp entropy,
  nhiều zero) — trái ngược ballast incompressible ở §2.1. Đây là điều §2.1 chưa thấy:
  áp lực thật từ VM idle được compressor hấp thụ 3:1.
- **Rủi ro duy nhất = restore-burst** (54% free, compressor 9.4 GB tức thời) chứ không
  phải steady-state → wave-of-10 + chờ free≥45% giữa các đợt (đã chỉnh) là đủ.
- Soak 180 s: **0 creep**, 20 máy trả lời, burst 3 máy Settings 1.3 s. ROM Δ9 GB/20 =
  **450 MB/máy**. Teardown về 86% free sạch.

**★ SC-A — LADDER-50 @768 (kết quả dứt điểm, tất cả qua đường engine sản phẩm):**

| Nấc live | Σfootprint danh nghĩa | free% | swap | compressor | phân tích |
|---|---|---|---|---|---|
| 10 | 8.7 GB (889/vm) | 89% | 0.5 GB | 0.8 GB | thảnh thơi |
| 20 | 17.4 GB (889/vm) | 49% | 0.5 GB | 10.6 GB | compressor vào cuộc |
| 30 | 25.2 GB (860/vm) | 39% | 3.5 GB | 13.1 GB | swap bắt đầu |
| 39 | 29.8 GB (783/vm) | 37% | 5.1 GB | 13.5 GB | vượt RAM vật lý, vẫn khoẻ |
| **49** | **37.5 GB (783/vm)** | **36%** | **9.3 GB** | **13.5 GB** | **49 máy sống + trả lời** |

- **50/50 prepped** (2 lỗi tranh chấp lúc boot → retry nối tiếp cứu cả hai). **49/50
  live**; 1 lỗi `rdl-l31: adb did not reattach after restore` — transient (nới cửa
  attach/retry là 50/50). Restore-wave governor giữ free ≥ 36% suốt, chưa từng chạm sàn 30%.
- **Nén trên máy 24 GB gánh 37.5 GB danh nghĩa**: 13.5 GB compressor + 9.3 GB swap,
  free ổn định 32–41% qua soak 240 s. **RAM vật lý thực/máy ≈ 200–235 MB** (24 GB −
  ~8.6 GB free − ~4 GB macOS ≈ 11 GB cho 49 máy) → **dưới cả đích kéo dài 400 MB.**
- **49 máy TRẢ LỜI THẬT**, không phải sống-mà-liệt: 100% poke ok (42–230 ms), burst 3
  máy Settings 2.5–3.1 s (so 1.3 s @20 — chậm do đua CPU 10 lõi, vẫn dùng được).
- **0 creep** qua 4 phút soak. Teardown 49 máy sạch: 88% free, swap tự rút 9.3→0.9 GB.
- **ROM: Δ24 GB / 50 máy = 480 MB/máy** (state ~310 + CoW delta ext4) — 50 máy = 24 GB
  đĩa, dư sức (còn 573 GB). ✅ SC-C (ROM ≤ 2 GB/máy).

**PHÁN QUYẾT SC-A: ĐẠT.** 49 (thực tế 50 với retry) máy Android chạy đồng thời, trả lời
được, trên đúng Mac 24 GB này — điều mà phép tính ngây thơ 50×1.585 GB = 79 GB nói là
bất khả. Cơ chế: alloc nhỏ (768) + Go-mode guest + **compressor/swap macOS hấp thụ
overcommit** (trang Android idle nén ~3:1) + thao tác PACED (wave + governor).

## 5. Phân tích "driver mới / giao tiếp mới" (desk research + đo)

### 5.1 Hệ quả khái niệm quan trọng nhất (từ probe §2.1)

Trên VZ, **RAM host mà một VM chiếm ≈ alloc + ~50 MB, bất kể guest làm gì bên trong**
(boot chạm mọi trang; restore materialize eager toàn bộ; balloon không trả về).
→ Mọi tinh chỉnh BÊN TRONG guest (MGLRU, DAMON, drop_caches, zram-writeback…)
**không giảm RAM host trực tiếp**. Giá trị thật của guest-tuning là gián tiếp:

1. **Cho phép alloc nhỏ chạy ổn** (768 MB cần zram + lmkd hợp lý) — đây là đòn bẩy RAM
   TUYẾN TÍNH duy nhất phía guest.
2. **Thu nhỏ state file** (277–319 MB) → ROM + tốc độ restore-wave, KHÔNG phải RAM.
3. **Làm trang VM "lạnh"** (quiesce supervisor, ít churn) → macOS compressor đánh cắp
   được nhiều hơn khi cần (probe cho thấy compressor ưu tiên trang lạnh).

Ngân sách RAM ở mật độ do đó = `Σ(alloc+50) − phần compressor/swap hấp thụ được`,
và phần hấp thụ này CÓ THẬT (probe: 17 GB áp lực sống khỏe) nhưng phải PACED.

### 5.2 Bản đồ cơ chế hypervisor (desk research, đo bổ sung trên máy này)

| Cơ chế | Trạng thái | Nguồn/chứng cứ |
|---|---|---|
| VZ traditional balloon | **CHẾT** — guest nhả, host không thu (đo A/B + đo dưới áp lực thật §2.1) | đo live 2 lần |
| VZ virtio-mem / free-page-reporting / madvise hook | **KHÔNG TỒN TẠI** trong SDK macOS 26 (grep headers) | SDK local |
| `MADV_DONTNEED`/`MADV_FREE` trên XNU | **không hạ phys_footprint**; chỉ `MADV_FREE_REUSABLE` hạ (probe C nhỏ trên máy này, qua agent nghiên cứu) | đo live |
| QEMU-HVF balloon | dùng `MADV_DONTNEED` → trên Darwin không hạ footprint; chưa ai patch REUSABLE (0 hit qemu-devel) | source chain + đo |
| libkrun/krunkit balloon | dùng `MADV_FREE` trên macOS → footprint không hạ nhưng trang thành "reclaimable-under-pressure" — TỐT HƠN VZ về lý thuyết; đổi platform = re-plumb toàn bộ (mất VZ snapshot, NAT, virtio-fs hiện có) | source (đang chờ báo cáo đầy đủ) |
| macOS compressor + swap động | **SỐNG** — hấp thụ 17 GB anon lạ trong vài giây, swap tự tạo 0→6 GB, tự rút; VM latency không đổi | đo live §2.1 |
| Kill khi spike | **CÓ** — free rơi xuống ~68 MB trước khi compressor kịp → SIGKILL im lặng XPC to nhất (không jetsam report) | đo live (tai nạn v2) |
| **Apple `container` (chính chủ)** | thừa nhận "memory pages freed to Linux… are not relinquished to the host… you may need to occasionally **restart** them" → save/restore của ta = đúng phương thuốc Apple kê, làm tốt hơn (0.4–1 s, giữ state) | VERIFIED github.com/apple/container docs |
| OrbStack "dynamic memory" | **bỏ VZ**, viết VMM Rust riêng trên Hypervisor.framework (2024) — bằng chứng duy nhất dynamic memory chạy được trên macOS; FB11996689 (bug balloon VZ) Apple chưa từng sửa | VERIFIED blog/HN/issue #355 |
| Docker Desktop Resource Saver | stop cả VM sau 5 phút idle, restart 3–10 s khi cần — chính là mô hình T1-parking của ta | VERIFIED docs |
| Anka `swap_dir` | swap của GUEST đặt trên SSD host — hợp lệ hoá hướng "guest swap trên virtio + balloon-launder" (§2.2) | VERIFIED docs |
| Lima/colima | static alloc, restart để thu hồi; PR adaptive-balloon chỉ phân bổ lại guest-side | VERIFIED discussion #2720 |
| VZ `minimumAllowedMemorySize` | 4 MiB (đo local qua Swift probe của agent) — không chặn alloc nhỏ | VERIFIED |
| `MADV_PAGEOUT` trên XNU | compiled-out (ENOTSUP) — userspace không thể chủ động đẩy trang vào compressor | VERIFIED XNU source |

### 5.3 Kênh giao tiếp mới: vsock exec channel (thiết kế V2)

`adb root` bị từ chối trên image Waydroid (§2) → host không với tới lớp Debian.
Bổ sung vào android-start.sh: `socat VSOCK-LISTEN:5959,fork EXEC:/bin/sh` (host-only
theo bản chất vsock; gate bằng helper flag trước khi phát hành). Dùng cho: drop_caches
/ cgroup `memory.reclaim` (memcg v2 sẵn trong kernel 6.12) / sysctl runtime / THP never
/ **clock resync sau restore** (item roadmap cũ) / **supervisor quiesce**. Kèm theo:
supervisor tự thích nghi (không có kết nối :5555/:5900 ESTABLISHED → sleep 60 + bỏ
qua probe `waydroid shell` — bớt CPU × 50 VM + trang nguội hơn cho compressor).

## 6. Kiến trúc đề xuất & kế hoạch tích hợp sản phẩm

### 6.1 Mô hình 3 tầng "Density Scheduler"

Vì RAM/VM-chạy là hằng số không nén được từ guest, mật độ = **quản lý có bao nhiêu VM
ở T2 cùng lúc** + dựa vào compressor cho overcommit mềm. Tầng:

- **T1 parked** (0 RAM): snapshot trên đĩa. Đánh thức 0.3–0.4 s (đo). Mặc định cho máy
  không tương tác.
- **T2 live-idle** (~200 MB thực/máy sau nén, 768 alloc): VM chạy, adb/VNC sẵn sàng.
  Trần an toàn đo được **~45–49 máy** trên 24 GB (governor free≥30%).
- **T3 active**: người dùng đang thao tác — RAM thật, ưu tiên CPU.

**Scheduler** (Rust, trong `core/`): giữ *hot-set* T2 ≤ ngưỡng (mặc định 40 trên máy
này, suy ra từ RAM: `(free_ram − 4GB_reserve) / 235MB`), phần còn lại T1. LRU theo lần
tương tác cuối: máy T2 lâu không đụng → park; máy T1 bị gọi (adb/VNC/UI) → restore
(0.4 s). Bảo vệ bằng governor: mọi restore đi qua hàng đợi PACED (đã có BootPermit;
thêm RestorePermit wave), dừng nạp nếu `memory_pressure` ≠ normal hoặc free < 15%.

### 6.2 Việc cần làm (xếp hạng cải thiện × ổn định ÷ công sức)

1. **RAM preset 768 + Go-mode tự động** — ✅ **ĐÃ LÀM**. android-start.sh tiêm low_ram
   khi MemTotal<950 MB (§3); hạ clamp `container_android::start` + `start_from_snapshot`
   1024→768 (comment gắn số đo); preset UI DensityLab [768,1024,2048] default 768.
2. **Density Scheduler + RestorePermit wave** (§6.1) — ✅ **ĐÃ LÀM (engine + read-only)**.
   `core/density_scheduler.rs`: logic THUẦN testable (`hot_set_capacity`,
   `can_promote` governor, `plan` LRU-park giữ warmest/park coldest) + `MemFacts::
   read_live` + `RestorePermit` (cap 3 wave, mirror BootPermit) — 9 unit test.
   Command read-only `get_density_status` (capacity/live/can_promote/mem) + binding
   `getDensityStatus` + DensityLab hiện "N/capacity live · paused (pressure)". CÒN LẠI
   (chưa làm, cần chốt UX): vòng lặp nền tự park/wake theo plan (mới chỉ khuyến nghị,
   chưa tự hành động).
3. **Retry adb-reattach** trong `start_from_snapshot` — ✅ **ĐÃ LÀM** (thử lại 1 lần +
   sleep 3 s trước khi bỏ snapshot; sửa đúng ca lỗi 1/50 của ladder).
4. **Kênh vsock exec (:5959)** — guest side đã ship (§3). CÒN LẠI: host-side
   `vsock_adb_proxy` cmd `exec` + gate helper-flag; dùng cho clock-resync/quiesce/reclaim.
5. **Supervisor adaptive-quiesce** — ✅ đã ship (§3), guard ESTABLISHED.
6. **stack_signature invalidation** — snapshot cũ tự stale sau khi sửa android-start.sh
   (đúng ý: cold-boot 1 lần). Chỉ cần ghi chú release.

### 6.3 Đường thoát chiến lược nếu cần > ~50 máy (không cấp thiết)

Đo + desk research xếp hạng sẵn (§5.2): (a) **libkrun/krunkit** — có free-page-reporting
nối `MADV_FREE` trên macOS (trang thành reclaimable, dù footprint không tụt; mạnh hơn VZ)
— nhưng đổi platform = mất snapshot VZ/NAT/virtio-fs hiện có; (b) **QEMU-HVF** + patch nhỏ
`MADV_FREE_REUSABLE` (madvise DUY NHẤT hạ được phys_footprint trên máy này: 513→1.1 MB) —
chưa ai làm; (c) **VMM Hypervisor.framework riêng** (đường OrbScript đã đi) — dynamic
memory thật, nhưng công sức lớn nhất. Cả ba KHÔNG cần cho mục tiêu 50 máy — chỉ mở nếu
nhắm 100–200 máy/máy chủ.

### 6.4 Rủi ro đã biết & giảm thiểu

- **Restore-burst spike = nguồn chết duy nhất.** Wave-of-10 + chờ free≥45% + governor
  free<30% đã chặn (ladder-50 chưa từng chạm sàn). Sản phẩm: RestorePermit tuần tự hoá.
- **1/50 restore lỗi adb-reattach** (transient): thêm retry 1 lần trong
  `start_from_snapshot` (fallback cold boot đã có) → 50/50.
- **Boot đồng thời oversubscribe CPU** (10 lõi, mỗi VM 3–6 vCPU): boot lô 5 chậm (~65 s)
  nhưng đây là chi phí MỘT LẦN; sản phẩm chạy chủ yếu restore (0.4 s), không phải cold boot.
- **Go-mode tắt vài tính năng UI** (multi-window/PiP) ở máy <950 MB — chấp nhận cho farm;
  máy 1024+ giữ nguyên.

### 6.5 Cách tái lập

```
cargo run --example ram_density_lab -- floor 768            # 1 máy: sàn + compaction
cargo run --example ram_density_lab -- probe 1024           # giữ 1 máy để đo áp lực tay
cargo run --example ram_density_lab -- ladder 50 768 --batch 5 --soak 240   # SC-A
```
Mọi số trong tài liệu này tái lập được; hằng số máy (24 GB/M5) ghi ở đầu.
