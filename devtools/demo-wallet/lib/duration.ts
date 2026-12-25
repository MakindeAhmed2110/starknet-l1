/**
 * `seconds` in the few words a wallet shows: "45 s", "3 min", "2 h 30 min", "2 days". Whole
 * units only: a part below the largest two is left out.
 */
export function formatDuration(seconds: number): string {
  const whole = Math.max(0, Math.round(seconds));
  if (whole < 120) {
    return `${whole} s`;
  }
  const minutes = Math.floor(whole / 60);
  if (minutes < 120) {
    return `${minutes} min`;
  }
  const hours = Math.floor(minutes / 60);
  if (hours < 48) {
    const rest = minutes % 60;
    return rest === 0 ? `${hours} h` : `${hours} h ${rest} min`;
  }
  const days = Math.floor(hours / 24);
  const restHours = hours % 24;
  return restHours === 0 ? `${days} days` : `${days} days ${restHours} h`;
}

/** Wire tags in starknet_pq_ledger_core::Delay, in seconds. */
export const DELAY_SECONDS = [0, 600, 1800, 7200, 21600, 86400, 172800, 345600, 604800, 1209600, 2419200, 4838400];
