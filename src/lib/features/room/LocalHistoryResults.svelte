<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import type { HistoryAttachment, LocalHistoryCursor, Rpc } from '#src/generated/protocol';
  import { historyYield } from './history-paging.js';
  import RoomHistoryDateTimePicker from './RoomHistoryDateTimePicker.svelte';
  import {
    dateTime,
    LocalHistoryFile,
    parseHistoryBoundary,
    type ExportedMessage,
    type HistoryExportFormat,
    type HistoryCategory,
  } from './room-history-export.js';

  let {
    readPage,
    roomName,
    jump,
    preview,
  }: {
    readPage: Rpc['timeline']['historyLocal'];
    roomName: (id: string) => string;
    jump: (roomId: string, eventId: string) => void;
    preview: (roomId: string, attachment: HistoryAttachment, query: string) => void;
  } = $props();

  type Entry = ExportedMessage & {
    room: { id: string; name: string };
    attachment: HistoryAttachment | null;
  };
  type Filters = {
    query: string;
    searchTextAttachments: boolean;
    sender: string;
    after: string;
    before: string;
    category: HistoryCategory;
  };
  type Query = { filters: Filters; params: Omit<Parameters<typeof readPage>[0], 'cursor'> };

  const categories = [
    { value: 'all', label: '全部消息' },
    { value: 'file', label: '文件' },
    { value: 'media', label: '图片与视频' },
    { value: 'link', label: '含链接' },
  ] as const;
  const filters = $state<Filters>({
    query: '',
    searchTextAttachments: false,
    sender: '',
    after: '',
    before: '',
    category: 'all',
  });
  const senderListId = $props.id();
  let entries = $state.raw<Entry[]>([]);
  const senderOptions = $derived([
    ...new Map(entries.map((item) => [item.senderId, item.senderName])).entries(),
  ]);
  let active = $state.raw<Query | null>(null);
  const dirty = $derived(
    active !== null &&
      (active.filters.query !== filters.query ||
        active.filters.searchTextAttachments !== filters.searchTextAttachments ||
        active.filters.sender !== filters.sender ||
        active.filters.after !== filters.after ||
        active.filters.before !== filters.before ||
        active.filters.category !== filters.category)
  );
  const invalidRange = $derived(
    Boolean(filters.after && filters.before && filters.after > filters.before)
  );
  let pageStarts = $state.raw<(LocalHistoryCursor | null)[]>([null]);
  let next = $state.raw<LocalHistoryCursor | null>(null);
  let busy = $state<'query' | 'export' | null>(null);
  let status = $state('');
  let sessionOnly = $state(false);
  let format = $state<HistoryExportFormat>('txt');
  let generation = 0;
  let results = $state<HTMLElement>();

  onMount(() => {
    void runQuery();
  });
  onDestroy(() => {
    generation += 1;
  });

  async function read(query: Query, cursor: LocalHistoryCursor | null, serial: number) {
    const page = await readPage({ ...query.params, cursor });
    if (serial !== generation) return null;
    // historyLocal walks raw rows in descending (ts, id) order, even on empty pages.
    const nextCursor = page.cursor;
    if (
      cursor &&
      nextCursor &&
      (nextCursor.timestamp > cursor.timestamp ||
        (nextCursor.timestamp === cursor.timestamp && nextCursor.id >= cursor.id))
    ) {
      throw new Error('Local history pagination did not advance');
    }
    sessionOnly = page.session_only;
    return {
      cursor: page.cursor,
      entries: page.items.map((item): Entry => ({
        room: { id: item.room_id, name: roomName(item.room_id) },
        eventId: item.event_id,
        timestamp: item.timestamp,
        body: item.body,
        attachment: item.attachment,
        senderId: item.sender,
        // eslint-disable-next-line no-restricted-properties -- local history projects a cached name, not a timeline profile
        senderName: item.sender_name ?? item.sender,
        category: item.kind,
        links: item.links,
        hasLink: item.links.length > 0,
      })),
    };
  }

  async function showPage(starts: (LocalHistoryCursor | null)[]): Promise<void> {
    const query = active;
    if (!query) return;
    const serial = ++generation;
    busy = 'query';
    status = '正在查找本机记录…';
    let cursor = starts.at(-1) ?? null;
    let slice = performance.now();
    try {
      for (;;) {
        if (serial !== generation) return;
        const page = await read(query, cursor, serial);
        if (!page) return;
        cursor = page.cursor;
        if (!page.entries.length && !cursor && starts.length > pageStarts.length) {
          next = null;
          status = '没有更多符合条件的记录。';
          return;
        }
        if (page.entries.length || !cursor) {
          entries = page.entries;
          pageStarts = starts;
          next = cursor;
          status = entries.length
            ? `第 ${starts.length} 页 · ${entries.length} 条`
            : starts.length === 1
              ? '本机没有符合条件的记录。'
              : '没有更多符合条件的记录。';
          results?.scrollTo(0, 0);
          return;
        }
        if (performance.now() - slice >= 8) {
          await historyYield();
          slice = performance.now();
        }
      }
    } catch (error) {
      if (serial === generation) {
        console.warn('[sable history] Could not search local records', error);
        status = '无法读取本机记录，请重试。';
      }
    } finally {
      if (serial === generation) busy = null;
    }
  }

  async function runQuery(): Promise<void> {
    if (busy) return;
    const after = filters.after ? parseHistoryBoundary(filters.after, false) : null;
    const before = filters.before ? parseHistoryBoundary(filters.before, true) : null;
    if (
      (filters.after && after === null) ||
      (filters.before && before === null) ||
      (after !== null && before !== null && after > before)
    ) {
      status = '请选择有效的日期范围。';
      return;
    }
    active = {
      filters: { ...filters },
      params: {
        after,
        before: before ?? Date.now(),
        filter: {
          query: filters.query,
          search_text_attachments: filters.searchTextAttachments,
          sender: filters.sender,
          kind: filters.category === 'all' ? null : filters.category,
        },
      },
    };
    entries = [];
    next = null;
    pageStarts = [null];
    await showPage([null]);
  }

  async function exportAll(): Promise<void> {
    const query = active;
    if (!query || busy || dirty || !entries.length) return;
    const serial = ++generation;
    const output = new LocalHistoryFile(format);
    busy = 'export';
    status = '正在读取符合条件的本机记录…';
    let cursor: LocalHistoryCursor | null = null;
    let slice = performance.now();
    try {
      do {
        if (serial !== generation) return;
        const page = await read(query, cursor, serial);
        if (!page) return;
        output.addNewestFirstPage(page.entries);
        cursor = page.cursor;
        if (cursor && performance.now() - slice >= 8) {
          status = `正在导出 · 已整理 ${output.count} 条`;
          await historyYield();
          slice = performance.now();
        }
      } while (cursor);
      if (serial !== generation) return;
      if (output.count) {
        const { after, before, query: term, category } = query.filters;
        output.save(
          [
            '仅含本机已保存且匹配的记录，未补读服务器历史',
            after && `从 ${after.replace('T', ' ')}`,
            before && `截至 ${before.replace('T', ' ')}`,
            query.filters.sender && `发送者：${query.filters.sender}`,
            term && `关键词：${term}`,
            category !== 'all' && categories.find((choice) => choice.value === category)?.label,
          ]
            .filter(Boolean)
            .join('；')
        );
        status = `已导出 ${output.count} 条本机记录。`;
      } else {
        status = '当前本机没有符合条件的记录。';
      }
    } catch (error) {
      if (serial === generation) {
        console.warn('[sable history] Could not export local records', error);
        status = '导出未完成，没有生成文件。请重试。';
      }
    } finally {
      if (serial === generation) busy = null;
    }
  }

  function stop(): void {
    const exporting = busy === 'export';
    generation += 1;
    busy = null;
    status = exporting ? '已停止导出，没有生成文件。' : '已停止查找。';
  }
</script>

<div class="local-history">
  <form
    class="local-filters"
    onsubmit={(event) => {
      event.preventDefault();
      void runQuery();
    }}
  >
    <div class="dates">
      <RoomHistoryDateTimePicker
        label="开始时间"
        value={filters.after}
        onChange={(value) => (filters.after = value)}
      />
      <RoomHistoryDateTimePicker
        label="结束时间"
        value={filters.before}
        onChange={(value) => (filters.before = value)}
        alignEnd
        upperBound
      />
    </div>
    <div class="fields">
      <label
        >关键词<input type="search" placeholder="搜索消息内容" bind:value={filters.query} /></label
      >
      <label
        >发送者<input
          type="search"
          list={senderListId}
          placeholder="选择或输入发送者"
          bind:value={filters.sender}
        /></label
      >
      <datalist id={senderListId}>
        {#each senderOptions as [id, name] (id)}<option value={id}>{name}</option>{/each}
      </datalist>
      <label
        >消息类型<select bind:value={filters.category}>
          {#each categories as category (category.value)}
            <option value={category.value}>{category.label}</option>
          {/each}
        </select></label
      >
      {#if busy}
        <button class="action" type="button" onclick={stop}
          >停止{busy === 'query' ? '查找' : '导出'}</button
        >
      {:else}
        <button class="action primary" type="submit" disabled={invalidRange}>查找</button>
      {/if}
    </div>
    <label class="attachment-search">
      <input type="checkbox" bind:checked={filters.searchTextAttachments} />
      搜索文本附件内容（.md、.txt）
    </label>
    <p class="scope">
      仅搜索本机缓存。要补读旧消息或附件，请先选房间。{sessionOnly
        ? ' 当前记录仅在本次会话内保留。'
        : ''}
    </p>
    <p class="status" aria-live="polite">
      {invalidRange
        ? '开始时间不能晚于结束时间。'
        : dirty && !busy
          ? '筛选条件已更改，点「查找」更新结果。'
          : status}
    </p>
  </form>
  <section class="results" aria-label="跨房间聊天记录" bind:this={results}>
    {#if !dirty}
      {#each entries as entry (`${entry.room.id}/${entry.eventId}`)}
        <article>
          <header>
            <strong class="room-name">{entry.room.name}</strong>
            <span>{entry.senderName}</span>
            <time>{dateTime(entry.timestamp)}</time>
            <button
              class="jump-message"
              type="button"
              onclick={() => jump(entry.room.id, entry.eventId)}
            >
              跳转到消息
            </button>
          </header>
          <p>{entry.body}</p>
          {#if entry.attachment?.hit}
            {@const file = entry.attachment}
            <button
              class="file-hit"
              type="button"
              onclick={() => preview(entry.room.id, file, filters.query.trim())}
              >{entry.attachment.hit.snippet}</button
            >
          {/if}
        </article>
      {/each}
    {/if}
  </section>
  <footer>
    <div class="actions">
      {#if pageStarts.length > 1}
        <button
          class="action"
          type="button"
          disabled={Boolean(busy) || dirty}
          onclick={() => void showPage(pageStarts.slice(0, -1))}>上一页</button
        >
      {/if}
      {#if next}
        <button
          class="action"
          type="button"
          disabled={Boolean(busy) || dirty}
          onclick={() => {
            if (next) void showPage([...pageStarts, next]);
          }}>下一页</button
        >
      {/if}
    </div>
    <div class="actions">
      <select aria-label="导出格式" bind:value={format} disabled={busy === 'export'}>
        <option value="txt">TXT (.txt)</option>
        <option value="md">Markdown (.md)</option>
        <option value="html">HTML (.html)</option>
      </select>
      <button
        class="action primary"
        type="button"
        disabled={Boolean(busy) || dirty || !entries.length}
        onclick={() => void exportAll()}
      >
        导出全部匹配记录
      </button>
    </div>
  </footer>
</div>

<style>
  .local-history {
    display: grid;
    grid-row: 2 / -1;
    grid-template-rows: auto minmax(0, 1fr) auto;
    min-height: 0;
  }

  .local-filters {
    display: grid;
    gap: var(--space-200);
    padding: var(--space-300) var(--space-400);
  }

  .dates,
  .fields,
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-200);
  }

  .fields {
    align-items: end;
  }

  label {
    display: grid;
    flex: 1 1 9rem;
    gap: var(--space-100);
    min-width: 0;
  }

  .attachment-search {
    align-items: center;
    display: flex;
  }

  input[type='search'],
  select,
  .action {
    background: var(--surface-container);
    border: var(--border-width) solid var(--surface-container-line);
    border-radius: var(--radius);
    color: inherit;
    font: inherit;
    min-width: 0;
    padding: var(--space-200) var(--space-200);
  }

  .scope,
  .status {
    margin: 0;
  }

  .scope,
  time {
    opacity: 0.75;
  }

  .status {
    min-height: 1.4em;
  }

  .results {
    border-block: var(--border-width) solid var(--surface-container-line);
    overflow: auto;
    padding-inline: var(--space-400);
  }

  article {
    border-bottom: var(--border-width) solid var(--surface-container-line);
    padding-block: var(--space-300);
  }

  header {
    align-items: baseline;
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-200);
  }

  article p {
    margin: var(--space-100) 0 0;
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }

  .file-hit {
    background: var(--surface-var-container);
    border: var(--border-width) solid var(--surface-container-line);
    border-radius: var(--radius);
    color: inherit;
    cursor: pointer;
    display: block;
    font: inherit;
    margin-block-start: var(--space-200);
    overflow-wrap: anywhere;
    padding: var(--space-200);
    text-align: start;
    white-space: pre-wrap;
  }

  .file-hit:hover {
    border-color: var(--primary-main);
  }

  .room-name {
    overflow-wrap: anywhere;
  }

  .jump-message {
    background: none;
    border: 0;
    color: var(--primary-main);
    cursor: pointer;
    font: inherit;
    margin-inline-start: auto;
    padding: var(--space-100) var(--space-200);
  }

  .jump-message:hover {
    text-decoration: underline;
  }

  footer {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-200);
    justify-content: space-between;
    padding: var(--space-300) var(--space-400);
  }

  .primary {
    background: var(--primary-container);
    color: var(--primary-on-container);
  }

  .action:disabled {
    opacity: 0.5;
  }

  @media (width <= 36rem) {
    .dates > :global(*) {
      flex: 1;
      min-width: 0;
    }

    .fields label {
      flex-basis: 40%;
    }
  }
</style>
