import "./loading-mascot.css";

export default function LoadingMascot({ size = "small" }: {
  size?: "small" | "medium" | "large";
}) {
  return (
    <span className="loading-mascot" data-size={size} aria-hidden="true">
      <span />
    </span>
  );
}
