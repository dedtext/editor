import { localDay } from "./time";

export function byDay(sailings: Sailing[], port: Port) {
  return Object.groupBy(sailings, (s) => localDay(s.leaves, port.zone));
}
