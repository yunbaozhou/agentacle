export function getRemainingMs(targetIso: string, now = Date.now()) {
  return Math.max(0, new Date(targetIso).getTime() - now);
}

export function isUnderOneDay(targetIso: string, now = Date.now()) {
  const remainingMs = getRemainingMs(targetIso, now);
  return remainingMs > 0 && remainingMs < 86_400_000;
}

export function formatCountdown(targetIso: string, now = Date.now()) {
  const totalSeconds = Math.ceil(getRemainingMs(targetIso, now) / 1000);
  const hours = Math.floor(totalSeconds / 3600);
  const minutes = Math.floor((totalSeconds % 3600) / 60);
  const seconds = totalSeconds % 60;

  return [hours, minutes, seconds]
    .map((value) => value.toString().padStart(2, "0"))
    .join(":");
}
