/** The room of the window's own buttons, which macOS draws there, in one size at any zoom. In a browser they are drawn here. */
export const Lights = ({ margin }: { margin: number }) => (
  <span aria-hidden data-tauri-drag-region className="tls" style={{ marginRight: margin }}>
    {["#ff5f57", "#febc2e", "#28c840"].map((it) => (
      <i key={it} className="tl" style={{ background: "isTauri" in window ? "none" : it }} />
    ))}
  </span>
);
