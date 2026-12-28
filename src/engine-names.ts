// What the speech engines are called. Settings → Speech is the measure, and
// every other page that names one takes the name from here.
export const ENGINE_NAMES = {
  parakeet_int8: "Parakeet Standard",
  parakeet_int8_202612: "Parakeet · Dec 2026",
  parakeet_fp32: "Parakeet Max",
  canary: "Canary Multilingual",
  canary_202612: "Canary · Dec 2026",
  native: "Apple Speech",
  cloud: "Cloud",
} as const;
