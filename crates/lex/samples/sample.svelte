<!-- A list of todos, as a Svelte component. -->
<script lang="ts">
  import { fade } from "svelte/transition";

  let { title = "Todos" }: { title?: string } = $props();
  let todos = $state<{ id: number; text: string; done: boolean }[]>([]);
  let draft = $state("");
  let remaining = $derived(todos.filter((t) => !t.done).length);

  function add() {
    if (draft) todos.push({ id: Date.now(), text: draft, done: false });
    draft = "";
  }
</script>

<svelte:head>
  <title>{title}</title>
</svelte:head>

<section class="todos" class:empty={todos.length === 0}>
  <h1>{title} ({remaining} left)</h1>
  <input bind:value={draft} placeholder="What needs doing?" onkeyup={(e) => {
    if (e.key === "Enter") add();
  }} />
  {#if todos.length}
    <ul>
      {#each todos as todo, i (todo.id)}
        <li transition:fade class={todo.done ? "done" : ""} onclick={() => (todo.done = !todo.done)}>
          {i + 1}. {todo.text}
        </li>
      {/each}
    </ul>
  {:else}
    <p>Nothing yet.</p>
  {/if}
  {#await fetch("/api/hint") then response}
    <p>{@html response.statusText}</p>
  {:catch error}
    <p class="error">{error.message}</p>
  {/await}
  <Footer {...$$restProps} count={todos.length} />
</section>

<style lang="less">
@accent: #3b82f6;

.todos h1 { color: @accent; }
.done { text-decoration: line-through; }
</style>
