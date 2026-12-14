import { useLayoutEffect, useRef } from "react";

/** A single highlight follows the selected button, even across wrapped rows. */
export function SelectionMarker({ active }: { active: string }) {
  const marker = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    const node = marker.current;
    const group = node?.parentElement;
    const button = group?.querySelector<HTMLElement>(
      'button[aria-current="page"],button[aria-pressed="true"]',
    );
    if (!node || !group || !button) return;
    const place = () => {
      // Buttons use the positioned group as their offset parent. This keeps
      // hover and press transforms out of the measured selection.
      const { offsetLeft, offsetTop, offsetWidth, offsetHeight } = button;
      node.style.width = offsetWidth + "px";
      node.style.height = offsetHeight + "px";
      node.style.transform =
        "translate3d(" + offsetLeft + "px," + offsetTop + "px,0)";
    };
    place();
    const observer = new ResizeObserver(place);
    observer.observe(group);
    group.querySelectorAll("button").forEach((item) => observer.observe(item));
    return () => observer.disconnect();
  }, [active]);
  return <span aria-hidden="true" className="selection-marker" ref={marker} />;
}
