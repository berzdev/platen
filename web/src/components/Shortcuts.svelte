<script lang="ts">
  import Modal from './Modal.svelte';
  import { t } from '../lib/i18n.svelte';

  let { onClose }: { onClose: () => void } = $props();

  type Row = [string[], Parameters<typeof t>[0]];
  const groups: [Parameters<typeof t>[0], Row[]][] = $derived([
    ['shortcuts.bed', [
      [[t('key.space')], 'shortcuts.scan'],
      [['P'], 'shortcuts.preview'],
      [['1', '2', '3'], 'shortcuts.presets'],
      [[t('key.esc')], 'shortcuts.cancel'],
      [['Del'], 'shortcuts.delete'],
      [['←', '↑', '→', '↓'], 'shortcuts.moveRegion'],
      [['Q', 'E'], 'shortcuts.rotateRegion'],
    ]],
    ['shortcuts.viewer', [
      [['←', '→'], 'shortcuts.nav'],
      [['R'], 'shortcuts.rotate'],
      [['+', '−', '0', '1'], 'shortcuts.zoom'],
      [['O'], 'shortcuts.original'],
    ]],
    ['shortcuts.general', [
      [['Ctrl', 'Click'], 'shortcuts.select'],
      [['Shift', 'Click'], 'shortcuts.range'],
      [['?'], 'shortcuts.help'],
    ]],
  ]);
</script>

<Modal title={t('shortcuts.title')} {onClose} width="460px">
  <div class="wrap">
    {#each groups as [title, rows]}
      <h3 class="label-caps">{t(title)}</h3>
      <ul>
        {#each rows as [keys, label]}
          <li>
            <span>{t(label)}</span>
            <span class="keys">{#each keys as k}<kbd>{k}</kbd>{/each}</span>
          </li>
        {/each}
      </ul>
    {/each}
  </div>
</Modal>

<style>
  .wrap { padding: 6px 20px 18px; }
  h3 { margin-top: 12px !important; }
  ul { list-style: none; margin: 0; padding: 4px 0 6px; }
  li { display: flex; justify-content: space-between; align-items: center; gap: 16px; padding: 7px 0; border-bottom: 1px solid var(--line); }
  li:last-child { border-bottom: none; }
  .keys { display: flex; gap: 4px; flex: none; }
</style>
