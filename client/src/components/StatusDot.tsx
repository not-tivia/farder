import { availabilityName, type Availability } from "../lib/myStatus";

/** The dot on a picture. Not by colour alone: away is a ring, busy has a bar. */
export default function StatusDot({ is, className }: { is: Availability; className: string }) {
  return <span className={`${className}${is === "online" ? "" : ` is-${is}`}`} title={availabilityName(is)} />;
}
