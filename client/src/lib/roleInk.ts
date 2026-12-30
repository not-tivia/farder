/** A role's colour for words: moved towards the skin's own ink, because people pick yellow for a light skin and navy for a dark one. */
export const roleInk = (color: string | null | undefined) => (color ? `color-mix(in srgb, ${color} 50%, var(--f-ink))` : undefined);
