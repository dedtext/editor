<!-- A list of todos, as a Vue single-file component. -->
<template>
  <section class="todos" :class="{ empty: todos.length === 0 }">
    <h1>{{ title }} ({{ remaining }} left)</h1>
    <input
      v-model.trim="draft"
      placeholder="What needs doing?"
      @keyup.enter="add(draft)"
    />
    <ul>
      <li
        v-for="(todo, index) in visible"
        :key="todo.id"
        :class="['todo', { done: todo.done }]"
        @click="toggle(index)"
      >
        <span v-if="todo.done">✓</span>
        {{ todo.text.length > 40 ? todo.text.slice(0, 40) + "…" : todo.text }}
      </li>
    </ul>
    <slot name="footer" :count="todos.length">
      <p v-else>Nothing yet.</p>
    </slot>
    <template #empty>
      <p>{{
        message
      }}</p>
    </template>
  </section>
</template>

<script setup lang="ts">
import { computed, ref } from "vue";

const props = defineProps<{ title: string }>();
const todos = ref<{ id: number; text: string; done: boolean }[]>([]);
const draft = ref("");
const remaining = computed(() => todos.value.filter((t) => !t.done).length);

function add(text: string) {
  if (text) todos.value.push({ id: Date.now(), text, done: false });
}
</script>

<style scoped lang="scss">
$accent: #3b82f6;

.todos {
  h1 { color: $accent; }
  .done { text-decoration: line-through; }
}
</style>
