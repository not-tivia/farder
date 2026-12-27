import { useEffect, useState } from "react";
import { LAYOUTS, LAYOUT_CHANGED, LAYOUT_INFO, getLayout } from "../../lib/layout";
import { changeLayout } from "../../lib/layoutWindow";
import RadioOption from "./RadioOption";

/**
 * The full window, the small single-window layout, or messenger mode. Changing it also resizes the
 * window; it is remembered on this device.
 */
export default function LayoutSettings() {
    // The choice itself: "Show everything" in messenger mode draws the full window without changing it.
    const [current, setCurrent] = useState(getLayout);
    useEffect(() => { const f = () => setCurrent(getLayout()); window.addEventListener(LAYOUT_CHANGED, f); return () => window.removeEventListener(LAYOUT_CHANGED, f); }, []);
    return (
        <div className="settings-panel">
            <h2 className="settings-panel-title">Window layout</h2>
            <div className="connect-section">
                <div className="connect-section-title">How you use Farder</div>
                {LAYOUTS.map((l) => (
                    <RadioOption
                        key={l}
                        selected={current === l}
                        label={LAYOUT_INFO[l].label}
                        description={LAYOUT_INFO[l].description}
                        onSelect={() => changeLayout(l)}
                    />
                ))}
            </div>
        </div>
    );
}
