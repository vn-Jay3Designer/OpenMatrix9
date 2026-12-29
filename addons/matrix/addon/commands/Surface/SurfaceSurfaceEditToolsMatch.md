# Match Surface

Sửa mặt để cạnh của nó khớp cạnh mặt đích như Rhino 5 MatchSrf (Position / Tangency / Curvature), giữ đầu kia.

- **Mã lệnh:** `SurfaceSurfaceEditToolsMatch`
- **Vị trí:** menu Surface, ô số 28
- **Icon:** `Resources/icons/surface-minimal/SurfaceSurfaceEditToolsMatch.svg`
- **Gọi bằng dòng lệnh:** `SurfaceSurfaceEditToolsMatch`, `MatchSrf`
- **Cách chạy:** nhấn Enter hoặc nhấp phải trong vùng vẽ để gửi giá trị hay xác nhận bước hiện tại. Esc để huỷ. [Chuột và phím tắt](../../surface-input.md)

## Cách dùng

1. Bấm gần cạnh mặt cần sửa.
2. Bấm gần cạnh mặt đích (cạnh đã cắt hay cạnh khối đều được).
3. Chọn Continuity khi xem trước, Enter.

## Tuỳ chọn (lệnh phụ)

- AutoChain: lấy luôn các cạnh nối mượt với cạnh đích.
- Continuity: Position / Tangency / Curvature.
- Average: hai mặt cùng đổi để gặp nhau ở giữa.

| Dòng lệnh | Ý nghĩa | Mặc định | Khoảng |
|---|---|---|---|
| `Average=` | Hai mặt cùng đổi, gặp ở giữa (MatchSrf) | No |  |
| `Continuity=` | Liên tục | tangency | position, tangency, curvature |
