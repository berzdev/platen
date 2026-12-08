<script lang="ts">
  // platen mark: a flatbed seen from above — glass with a tilted photo and the light bar.
  let { size = 28 }: { size?: number } = $props();
</script>

<svg width={size} height={size} viewBox="0 0 64 64" aria-hidden="true">
  <rect x="6" y="12" width="52" height="40" rx="8" fill="var(--accent)" />
  <rect x="11" y="17" width="42" height="26" rx="3" fill="var(--bg)" />
  <rect x="19" y="21" width="15" height="12" rx="1.5" fill="var(--accent)" opacity="0.55" transform="rotate(-8 26.5 27)" />
  <rect x="11" y="34" width="42" height="3" fill="var(--accent-strong)" />
  <rect x="11" y="31" width="42" height="3" fill="var(--accent-strong)" opacity="0.25" />
  <circle cx="49" cy="47.5" r="2" fill="var(--bg)" />
  <circle cx="42.5" cy="47.5" r="2" fill="var(--bg)" opacity="0.6" />
</svg>
