<script lang="ts">
  // Empty-state illustration: an open flatbed seen from above, photos on the glass, light bar sweeping.
  let { animate = true }: { animate?: boolean } = $props();
</script>

<svg class="art" class:animate viewBox="0 0 220 160" aria-hidden="true">
  <defs>
    <linearGradient id="pl-bar" x1="0" x2="0" y1="0" y2="1">
      <stop offset="0" stop-color="var(--accent)" stop-opacity="0" />
      <stop offset="0.5" stop-color="var(--accent-strong)" stop-opacity="0.95" />
      <stop offset="1" stop-color="var(--accent)" stop-opacity="0" />
    </linearGradient>
    <clipPath id="pl-glass"><rect x="34" y="34" width="152" height="94" rx="4" /></clipPath>
  </defs>
  <!-- lid, folded back -->
  <rect x="26" y="6" width="168" height="22" rx="6" fill="var(--bg-elev-2)" stroke="var(--line-strong)" />
  <rect x="96" y="26" width="28" height="6" rx="2" fill="var(--line-strong)" />
  <!-- body + glass -->
  <rect x="20" y="28" width="180" height="120" rx="12" fill="var(--bg-elev-2)" stroke="var(--line-strong)" />
  <rect x="34" y="34" width="152" height="94" rx="4" fill="var(--glass)" stroke="var(--line)" />
  <g clip-path="url(#pl-glass)">
    <g transform="rotate(-6 74 70)">
      <rect x="50" y="48" width="50" height="38" rx="1.5" fill="var(--bg-elev)" stroke="var(--line-strong)" />
      <rect x="54" y="52" width="42" height="26" fill="var(--accent)" opacity="0.35" />
      <path d="M54 78l12-12 8 7 6-5 16 10z" fill="var(--accent)" opacity="0.6" />
    </g>
    <g transform="rotate(4 140 92)">
      <rect x="116" y="72" width="44" height="34" rx="1.5" fill="var(--bg-elev)" stroke="var(--line-strong)" />
      <rect x="120" y="76" width="36" height="22" fill="var(--text-faint)" opacity="0.3" />
      <circle cx="146" cy="83" r="4" fill="var(--accent)" opacity="0.7" />
    </g>
    <rect class="bar" x="34" y="30" width="152" height="12" fill="url(#pl-bar)" />
  </g>
  <!-- buttons -->
  <circle cx="168" cy="139" r="3.5" fill="var(--line-strong)" />
  <circle cx="180" cy="139" r="3.5" fill="var(--accent)" />
</svg>

<style>
  .art { width: 220px; max-width: 70%; height: auto; display: block; }
  .bar { opacity: 0.9; }
  .animate .bar { animation: sweep 3.2s cubic-bezier(0.45, 0, 0.55, 1) infinite; }
  @keyframes sweep {
    0% { transform: translateY(0); opacity: 0; }
    10% { opacity: 1; }
    80% { opacity: 1; }
    100% { transform: translateY(92px); opacity: 0; }
  }
</style>
