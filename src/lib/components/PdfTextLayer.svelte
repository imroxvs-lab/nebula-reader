<!--
  Capa de texto transparente sobre la imagen de una página PDF, para poder
  seleccionar y copiar. Cada fragmento se coloca en su posición del PDF y se
  estira en horizontal hasta ocupar el mismo ancho, porque la fuente de pantalla
  no es la del documento.
-->
<script lang="ts">
  import type { TextSpan } from "#lib/types.ts";

  let { spans, width, height }: { spans: TextSpan[]; width: number; height: number } = $props();

  let layer: HTMLDivElement | undefined = $state();

  /** Separador para copiar: salto de línea si el siguiente fragmento empieza más abajo. */
  function breaksAfter(index: number): boolean {
    const current = spans[index];
    const next = spans[index + 1];
    return next !== undefined && next.y >= current.y + current.h * 0.5;
  }

  $effect(() => {
    // Se vuelve a ajustar si cambian los fragmentos o el tamaño en pantalla.
    void width;
    void height;
    if (!layer || spans.length === 0) return;
    const nodes = Array.from(layer.querySelectorAll<HTMLElement>(":scope > span"));
    // Primero todas las escrituras, luego todas las lecturas y al final las
    // escrituras: una sola maquetación en lugar de una por fragmento.
    for (const node of nodes) node.style.transform = "";
    const natural = nodes.map((node) => node.offsetWidth);
    nodes.forEach((node, index) => {
      const target = (spans[index]?.w ?? 0) * width;
      if (natural[index] > 0 && target > 0) node.style.transform = `scaleX(${target / natural[index]})`;
    });
  });
</script>

<div class="text-layer" bind:this={layer}>
  {#each spans as span, index (index)}
    <span
      style:left="{span.x * width}px"
      style:top="{span.y * height}px"
      style:font-size="{span.h * height}px">{span.text}</span
    >{#if breaksAfter(index)}<br role="presentation" />{:else}{" "}{/if}
  {/each}
</div>

<style>
  .text-layer {
    position: absolute;
    inset: 0;
    overflow: hidden;
    line-height: 1;
    font-family: sans-serif;
    /* Por encima de la imagen, pero invisible: solo se ve la selección. */
    color: transparent;
    user-select: text;
    cursor: text;
  }

  .text-layer span {
    position: absolute;
    white-space: pre;
    transform-origin: 0 0;
  }

  .text-layer br {
    user-select: none;
  }

  .text-layer ::selection {
    background: color-mix(in srgb, var(--accent-dark, #b4a3ff) 45%, transparent);
    color: transparent;
  }
</style>
