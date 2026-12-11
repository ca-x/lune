import "./loading-mascot.css";

export default function LoadingMascot({ size = "small", greeting }: {
  size?: "small" | "medium" | "large" | "scene";
  greeting?: "idle" | "wave";
}) {
  return (
    <span className="loading-mascot" data-size={size} data-greeting={greeting} aria-hidden="true">
      <span />
    </span>
  );
}
