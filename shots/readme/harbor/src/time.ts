export const localDay = (time: string, timeZone: string) =>
  new Date(time).toLocaleDateString("sv", { timeZone });
