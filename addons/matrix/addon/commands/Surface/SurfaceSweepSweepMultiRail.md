# Sweep Multi

Quét theo 2 đến 4 ray qua từ hai profile trở lên; mọi ray đều kéo tiết diện.

- **Mã lệnh:** `SurfaceSweepSweepMultiRail`
- **Vị trí:** menu Surface, ô số 19
- **Icon:** `Resources/icons/surface-minimal/SurfaceSweepSweepMultiRail.svg`
- **Gọi bằng dòng lệnh:** `SurfaceSweepSweepMultiRail`, `SweepMultiRail`, `SweepMulti`
- **Cách chạy:** nhấn Enter hoặc nhấp phải trong vùng vẽ để gửi giá trị hay xác nhận bước hiện tại. Esc để huỷ. [Chuột và phím tắt](../../surface-input.md)

## Cách dùng

1. Chọn 2, 3 hoặc 4 ray, Enter.
2. Chọn từ 2 profile trở lên, Enter.
3. Không chọn profile: tiết diện đi qua 3 ray trở lên.

## Tuỳ chọn (lệnh phụ)

- Closed: tiết diện kín (khi không có profile).

| Dòng lệnh | Ý nghĩa | Mặc định | Khoảng |
|---|---|---|---|
| `SweepTolerance=` | Dung sai quét (mm) | 0.001 | 0 … 1 |
| `Closed=` | Tiết diện kín | Yes |  |
