/** The node gives an earliest time in seconds. Only a later block can confirm the outcome. */
export function Countdown({ at, now, event = "release" }: {
  at: number;
  now: number;
  event?: "release" | "activation";
}) {
  const seconds = at - Math.floor(now / 1_000);
  const minutes = Math.floor(seconds / 60);
  const twoDigits = (value: number) => String(value).padStart(2, "0");
  const hours = minutes >= 60 ? Math.floor(minutes / 60) + ":" : "";
  return (
    <span className="countdown num" aria-live="off">
      {seconds > 0
        ? `Est. ${event} in ${hours}${twoDigits(minutes % 60)}:${twoDigits(seconds % 60)}`
        : `Awaiting ${event} block`}
    </span>
  );
}
