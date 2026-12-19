<script lang="ts" module>
  /** Entrada del índice tal como se muestra. */
  export interface TocItem {
    title: string;
    /** Nivel de anidamiento (0 = raíz). */
    level: number;
    /** Página mostrada (desde 1), o `null` si no se conoce (aún). */
    page: number | null;
    /** La entrada no lleva a ningún sitio del documento. */
    disabled?: boolean;
  }
</script>

<script lang="ts">
  import { tick, untrack } from "svelte";
  import { SvelteSet } from "svelte/reactivity";

  let {
    items,
    current,
    onselect,
  }: {
    items: TocItem[];
    /** Posición en `items` de la sección actual (−1 si ninguna). */
    current: number;
    onselect: (index: number) => void;
  } = $props();

  let list: HTMLUListElement | undefined = $state();

  /** Si cada entrada tiene subsecciones (la siguiente está más anidada). */
  const hasChildren = $derived(items.map((item, index) => (items[index + 1]?.level ?? -1) > item.level));
  const collapsible = $derived(hasChildren.some(Boolean));

  /** Antecesores de la entrada `index`, del más cercano a la raíz. */
  function ancestorsOf(index: number): number[] {
    const result: number[] = [];
    let level = items[index]?.level ?? 0;
    for (let i = index - 1; i >= 0 && level > 0; i--) {
      if (items[i].level < level) {
        result.push(i);
        level = items[i].level;
      }
    }
    return result;
  }

  // Al montar, solo se despliega la rama de la sección actual.
  const expanded = new SvelteSet<number>(untrack(() => ancestorsOf(current)));

  /** Una entrada se ve si todos sus antecesores están desplegados. */
  const visible = $derived.by(() => {
    const stack: number[] = [];
    return items.map((item, index) => {
      while (stack.length > 0 && items[stack[stack.length - 1]].level >= item.level) stack.pop();
      const shown = stack.every((ancestor) => expanded.has(ancestor));
      stack.push(index);
      return shown;
    });
  });

  function toggle(index: number) {
    if (expanded.has(index)) expanded.delete(index);
    else expanded.add(index);
  }

  function expandAll() {
    hasChildren.forEach((has, index) => has && expanded.add(index));
  }

  // Al cambiar la sección actual se despliega su rama y se mantiene a la vista
  // (centrada solo la primera vez).
  let firstScroll = true;
  $effect(() => {
    const index = current;
    if (!list) return;
    untrack(() => ancestorsOf(index).forEach((ancestor) => expanded.add(ancestor)));
    void tick().then(() => {
      list?.querySelector(".current")?.scrollIntoView({ block: firstScroll ? "center" : "nearest" });
      firstScroll = false;
    });
  });
</script>

{#if items.length === 0}
  <p class="empty">Este documento no tiene índice.</p>
{:else}
  {#if collapsible}
    <div class="actions">
      <button class="link" onclick={expandAll}>Expandir todo</button>
      <button class="link" onclick={() => expanded.clear()}>Contraer todo</button>
    </div>
  {/if}
  <ul bind:this={list}>
    {#each items as item, index (index)}
      {#if visible[index]}
        <li style:padding-left="{Math.min(item.level, 8) * 16}px">
          {#if hasChildren[index]}
            <button
              class="twisty"
              aria-expanded={expanded.has(index)}
              aria-label="{expanded.has(index) ? 'Contraer' : 'Expandir'} «{item.title}»"
              onclick={() => toggle(index)}
            >
              <span class="icon" class:open={expanded.has(index)} aria-hidden="true">&#xE76C;</span>
            </button>
          {:else if collapsible}
            <span class="spacer" aria-hidden="true"></span>
          {/if}
          <button
            class="entry"
            class:current={index === current}
            aria-current={index === current ? "location" : undefined}
            disabled={item.disabled}
            title={hasChildren[index] ? "Doble clic para desplegar o agrupar" : undefined}
            onclick={() => onselect(index)}
            ondblclick={() => hasChildren[index] && toggle(index)}
          >
            <span class="title">{item.title}</span>
            {#if item.page !== null}
              <span class="page" aria-label="página {item.page}">{item.page}</span>
            {/if}
          </button>
        </li>
      {/if}
    {/each}
  </ul>
{/if}

<style>
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }

  li {
    display: flex;
    align-items: flex-start;
  }

  button {
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: inherit;
  }

  button:hover:not(:disabled) {
    background: var(--panel-hover, rgba(127, 127, 127, 0.14));
  }

  .entry {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: baseline;
    gap: 12px;
    padding: 7px 12px 7px 6px;
    text-align: left;
    line-height: 18px;
    /* El doble clic no debe seleccionar el título. */
    user-select: none;
  }

  .entry:disabled {
    opacity: 0.55;
  }

  .entry.current {
    color: var(--accent);
    font-weight: 600;
  }

  .twisty,
  .spacer {
    flex-shrink: 0;
    width: 24px;
    height: 32px;
  }

  .twisty .icon {
    display: inline-block;
    font-size: 10px;
    transition: transform 120ms var(--ease);
  }

  .twisty .icon.open {
    transform: rotate(90deg);
  }

  .title {
    flex: 1;
    min-width: 0;
  }

  .page {
    flex-shrink: 0;
    font-size: 12px;
    font-weight: 400;
    opacity: 0.7;
    font-variant-numeric: tabular-nums;
  }

  .actions {
    display: flex;
    gap: 4px;
    margin: -2px 0 6px;
  }

  .link {
    padding: 3px 8px;
    font-size: 12px;
    opacity: 0.8;
  }

  .empty {
    margin: 4px 2px;
    font-size: 12px;
    opacity: 0.75;
  }
</style>
