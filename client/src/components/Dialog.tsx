import type { ReactNode } from "react";
import Icon from "./Icon";

/**
 * The one frame every small dialog uses: a title, a cross, and a body that scrolls when the window is too low for it. Without `onClose`
 * there is no cross and a click beside it does nothing: the person has to answer.
 */
export default function Dialog({ title, onClose, width = 420, zIndex = 2400, children }: { title: ReactNode; onClose?: () => void; width?: number; zIndex?: number; children: ReactNode }) {
  return (
    <div className="modal-overlay" style={{ zIndex }} onClick={onClose}>
      <div className="modal-dialog" role="dialog" aria-modal="true" style={{ width }} onClick={(e) => e.stopPropagation()}>
        <div className="modal-titlebar">
          <span>{title}</span>
          {onClose && <button className="modal-close" onClick={onClose} aria-label="Close"><Icon name="leave" slot="close" /></button>}
        </div>
        <div className="modal-body">{children}</div>
      </div>
    </div>
  );
}
