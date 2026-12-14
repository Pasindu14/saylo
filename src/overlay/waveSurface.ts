// The visible bitmap stays at physical display resolution. Render into a
// supersampled buffer first for consistent thin strokes on fractional displays.
export function createWaveSurface(
  canvas: HTMLCanvasElement,
  width: number,
  height: number,
) {
  const scale = Math.max(1, Math.min(4, window.devicePixelRatio));
  const output = canvas.getContext("2d");
  if (!output) return;
  canvas.width = Math.round(width * scale);
  canvas.height = Math.round(height * scale);
  // Resolve thin curves to physical pixels before the compositor samples
  // the bitmap. A 4x CSS shrink skips pixels on fractional Windows scales.
  const buffer = document.createElement("canvas");
  buffer.width = Math.min(canvas.width * 2, width * 4);
  buffer.height = Math.min(canvas.height * 2, height * 4);
  const context = buffer.getContext("2d");
  if (!context) return;
  const ctx = context;
  ctx.scale(buffer.width / width, buffer.height / height);
  output.globalCompositeOperation = "copy";
  ctx.lineJoin = "round";
  return {
    ctx,
    scale,
    present: () => output.drawImage(buffer, 0, 0, canvas.width, canvas.height),
  };
}
