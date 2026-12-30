import { useEffect } from "react";
import { createPortal } from "react-dom";

/** One picture over everything, as big as it is or as fits. A click or Escape closes it. */
export default function BigPicture({ src, name, shows, onClose }: { src: string; name: string; /** What it shows, in words. */ shows?: string | null; onClose: () => void }) {
  useEffect(() => {
    const key = (e: KeyboardEvent) => { if (e.key === "Escape") { e.stopPropagation(); onClose(); } };
    document.addEventListener("keydown", key, true);
    return () => document.removeEventListener("keydown", key, true);
  }, [onClose]);
  return createPortal(
    <div className="big-picture" role="dialog" aria-modal="true" aria-label={name} onClick={(e) => { e.stopPropagation(); onClose(); }}>
      <img src={src} alt={shows ?? name} />
      {shows && <p>{shows}</p>}
    </div>,
    document.body,
  );
}
