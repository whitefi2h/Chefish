import { useLayoutEffect, useId, useRef, type ReactNode } from "react";
import { X, UtensilsCrossed } from "lucide-react";
export function Badge({
  children,
  tone = "neutral",
}: {
  children: ReactNode;
  tone?: "neutral" | "green" | "warm" | "red";
}) {
  return <span className={`badge ${tone}`}>{children}</span>;
}
export function Food({
  image,
  name,
  className = "",
}: {
  image: string;
  name: string;
  className?: string;
}) {
  return (
    <img
      className={`food ${className}`}
      src={image.startsWith("data:image/") ? image : `/food/${image}.svg`}
      alt={image.startsWith("data:image/") ? name : `${name} · 本地插画占位`}
      onError={(e) => {
        if (!e.currentTarget.src.endsWith("/food/placeholder.svg")) {
          e.currentTarget.src = "/food/placeholder.svg";
        }
      }}
    />
  );
}
export function Empty({ children }: { children: ReactNode }) {
  return (
    <div className="empty">
      <UtensilsCrossed size={28} />
      <p>{children}</p>
    </div>
  );
}
export function Modal({
  title,
  children,
  onClose,
  drawer = false,
  className = "",
  dismissOnEscape = false,
  headerActions,
  headerLeading,
  animateEntrance = true,
}: {
  title: string;
  children: ReactNode;
  onClose: () => void;
  drawer?: boolean;
  className?: string;
  dismissOnEscape?: boolean;
  headerActions?: ReactNode;
  headerLeading?: ReactNode;
  animateEntrance?: boolean;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const titleId = useId();
  useLayoutEffect(() => {
    const el = ref.current!;
    const previous = document.activeElement as HTMLElement | null;
    const root = document.documentElement;
    const overflow = root.style.overflow;
    root.style.overflow = "hidden";
    el.showModal();
    el.querySelector<HTMLElement>("[data-dialog-autofocus]")?.focus();
    if (drawer) {
      // Keep the page's stable gutter; extend only the overlay to the viewport edge.
      const gap = window.innerWidth - el.getBoundingClientRect().right;
      el.style.right = `${-gap}px`;
    }
    const keyboard = previous?.matches(":focus-visible");
    const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;
    const body = el.querySelector<HTMLElement>(".dialog-body");
    // The dialog boundary stays fixed, including while its contents enter.
    const entrance =
      animateEntrance && !keyboard && !reduced
        ? el.animate([{ opacity: 0 }, { opacity: 1 }], {
            duration: 180,
            easing: "cubic-bezier(.22,1,.36,1)",
          })
        : null;
    const bodyEntrance =
      animateEntrance && !keyboard && !reduced && body
        ? body.animate(
            [
              {
                opacity: 0,
                transform: drawer ? "translateX(14px)" : "translateY(6px)",
              },
              { opacity: 1, transform: "translate(0, 0)" },
            ],
            {
              duration: 220,
              easing: "cubic-bezier(.32,.72,0,1)",
            },
          )
        : null;
    return () => {
      entrance?.cancel();
      bodyEntrance?.cancel();
      el.close();
      root.style.overflow = overflow;
      el.style.right = "";
      previous?.focus({ preventScroll: true });
    };
  }, [drawer, animateEntrance]);
  return (
    <dialog
      ref={ref}
      aria-labelledby={titleId}
      className={`${drawer ? "dialog drawer" : "dialog"} ${className}`}
      onMouseDown={(e) => {
        if (!drawer || e.target !== e.currentTarget) return;
        const bounds = e.currentTarget.getBoundingClientRect();
        if (
          e.clientX < bounds.left ||
          e.clientX > bounds.right ||
          e.clientY < bounds.top ||
          e.clientY > bounds.bottom
        )
          e.preventDefault();
      }}
      onDoubleClick={(e) => {
        if (!drawer || e.target !== e.currentTarget) return;
        const bounds = e.currentTarget.getBoundingClientRect();
        if (
          e.clientX < bounds.left ||
          e.clientX > bounds.right ||
          e.clientY < bounds.top ||
          e.clientY > bounds.bottom
        ) {
          e.preventDefault();
          window.getSelection()?.removeAllRanges();
          onClose();
        }
      }}
      onCancel={(e) => {
        e.preventDefault();
        if (dismissOnEscape) onClose();
      }}
    >
      <header className="dialog-head">
        {headerLeading}
        <h2 id={titleId}>{title}</h2>
        {headerActions}
        <button type="button" aria-label="关闭面板" onClick={onClose}>
          <X size={19} />
        </button>
      </header>
      <div className="dialog-body">{children}</div>
    </dialog>
  );
}
