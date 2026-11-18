import bitlabsMark from "../../assets/brand/bitlabs-mark.png";
import sayloMark from "../../assets/brand/saylo-mark.svg";

// Brand names, not UI copy, so they are never translated.
const BRAND_NAME = "Saylo";
const MAKER_NAME = "Bitlabs";

/** Saylo's mark: an orange speech bubble carrying the Flow Bar waveform. */
export const SayloMark = ({
  size,
  className,
}: {
  /** Height (and width) in px; the artwork is square. */
  size: number;
  className?: string;
}) => (
  <img
    src={sayloMark}
    alt=""
    aria-hidden="true"
    draggable={false}
    height={size}
    width={size}
    className={`select-none ${className ?? ""}`}
  />
);

/** The Bitlabs "B" mark (640×712, transparent): Saylo's maker credit. */
export const BitlabsMark = ({
  size,
  className,
}: {
  /** Height in px. */
  size: number;
  className?: string;
}) => (
  <img
    src={bitlabsMark}
    alt=""
    aria-hidden="true"
    draggable={false}
    height={size}
    width={Math.round((size * 640) / 712)}
    className={`select-none ${className ?? ""}`}
  />
);

/** Small "Bitlabs" credit: the B mark plus the studio name. */
export const BitlabsCredit = ({ className }: { className?: string }) => (
  <span
    className={`inline-flex items-center gap-[5px] font-ui text-tag leading-none text-ink-3 ${className ?? ""}`}
  >
    <BitlabsMark size={13} />
    <span className="font-medium tracking-[0.02em]">{MAKER_NAME}</span>
  </span>
);

/**
 * Saylo lockup: the Saylo mark plus the wordmark set in Jost.
 * `width` is the lockup's overall width, so call sites that sized the old
 * Handy wordmark keep their footprint.
 */
const SayloLogo = ({
  width = 120,
  showMark = true,
  className,
}: {
  width?: number;
  /** Off where the mark already sits beside it (onboarding mascot). */
  showMark?: boolean;
  className?: string;
}) => {
  const markHeight = Math.round(width * 0.32);
  return (
    <span
      className={`inline-flex items-center gap-[0.22em] font-ui leading-none text-text ${className ?? ""}`}
      style={{ width, fontSize: Math.round(width * 0.27) }}
    >
      {showMark && <SayloMark size={markHeight} />}
      <span className="font-semibold tracking-[-0.01em]">{BRAND_NAME}</span>
    </span>
  );
};

export default SayloLogo;
