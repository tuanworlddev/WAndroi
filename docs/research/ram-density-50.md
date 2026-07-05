# Báo cáo nghiên cứu — 50 máy Android trên một Mac 24 GB ("RAM-density-50")

**Ngày:** 2026-07-06 · **Máy:** Apple M5, 10 core, 24 GB, macOS 26.5.1, APFS
**Kế hoạch & tiêu chí:** `ram-density-50-plan.md` · **Harness:** `examples/ram_density_lab.rs`
**Phương pháp:** mọi con số đo LIVE trên máy này (footprint = `phys_footprint` của các
process `com.apple.Virtualization.VirtualMachine` + helper; hệ thống = `vm_stat`,
`sysctl vm.swapusage`, `memory_pressure -Q`). Trạng thái: **ĐANG CẬP NHẬT theo từng vòng.**

---

## 0. Kết luận điều hành (điền sau các vòng)

_(đang đo — xem §V1..V3)_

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
| 1024          | ✗    | 45.8   | (bug đv) | **319**   | **397**    | —       | —       | —        | —           | 680                | 319       | —        |
| 1024 (đo lại) | ✗    |        |          |           |            |         |         |          |             |                    |           |          |
| 768           | ✓    |        |          |           |            |         |         |          |             |                    |           |          |
| 512           | ✓    |        |          |           |            |         |         |          |             |                    |           |          |

### 2.1 Pressure probe — trang guest-RAM của VZ có reclaimable không?

Bối cảnh lý thuyết (desk research, đo xác nhận trên chính máy này): trên XNU,
`MADV_FREE`/`MADV_DONTNEED` **không hạ phys_footprint** — chỉ `MADV_FREE_REUSABLE`
mới hạ. Nghĩa là metric footprint có thể ĐÁNH LỪA: trang có thể vẫn reclaimable
dưới áp lực thật dù footprint không giảm → kết luận cũ "balloon = ngõ cụt" (dựa trên
footprint phẳng) **cần kiểm chứng lại bằng áp lực thật**.

Thiết kế: VM idle 1024 MB + ballast C (malloc+memset 256 MB/chunk) chiếm ~19 GB:

- (a) không balloon → đo compressor/swap "ăn" bao nhiêu trang VM, tốc độ, adb còn sống?
- (b) balloon 384 MB trước, rồi ballast → nếu hệ thống hấp thụ nhanh hơn/không cần nén
  → trang balloon LÀ reclaimable → balloon SỐNG LẠI cho bài toán mật độ.
- (c) sau restore (dirty=alloc) → phần zero-fill nén gần như miễn phí?

_(kết quả điền bên dưới)_

## 3. V2 — Guest/kernel knobs (E3) + ROM/caching (E5)

_(chưa chạy)_

## 4. V3 — Thang mật độ (E4)

_(chưa chạy)_

## 5. Phân tích "driver mới / giao tiếp mới" (desk research + đo)

_(agent nghiên cứu nền đang chạy — libkrun/krunkit, QEMU-HVF, OrbStack, Android low-RAM)_

## 6. Kiến trúc đề xuất & kế hoạch tích hợp sản phẩm

_(viết sau V3)_
