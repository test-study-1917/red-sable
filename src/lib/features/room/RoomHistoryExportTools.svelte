<script lang="ts">
  import { getContext, onDestroy, tick } from 'svelte';
  import { MediaQuery, SvelteMap } from 'svelte/reactivity';
  import CaretDownIcon from 'phosphor-svelte/lib/CaretDownIcon';
  import type {
    HistoryAttachment,
    HistoryCacheCursor,
    HistoryPageCursor,
    TimelineItemView,
  } from '#src/generated/protocol';
  import { startOfDay } from '#lib/day.js';
  import { holdOverlayBack } from '#lib/platform/overlay-back.svelte.js';
  import { scheduleInputs } from '#lib/features/composer/schedule-time.js';
  import { galleryItemId } from '#lib/ui/media/media-items.js';
  import { mediaViewerState } from '#lib/ui/media/media-viewer-state.svelte.js';
  import Select from '#lib/ui/primitives/Select.svelte';
  import Spinner from '#lib/ui/primitives/Spinner.svelte';
  import {
    HISTORY_EXPORT_CONTEXT,
    type RoomHistoryExportContext,
  } from './room-history-export-context.js';
  import type { Rpc } from '#src/generated/protocol';
  import { HistoryPacer, historyRates, historyYield, type HistoryRate } from './history-paging.js';
  import LocalHistoryResults from './LocalHistoryResults.svelte';
  import AttachmentReader from './media/AttachmentReader.svelte';
  import { readableFile } from './media/attachment-reader.js';
  import RoomHistoryDateTimePicker from './RoomHistoryDateTimePicker.svelte';
  import {
    historyFileParts,
    createHistoryText,
    createHistoryMarkdown,
    createHistoryHtml,
    dateTime,
    filterHistory,
    HistoryExportCache,
    mergeHistory,
    nameMap,
    parseHistoryBoundary,
    saveHistoryFile,
    type ExportedMessage,
    type HistoryExportFormat,
    type HistoryCategory,
    type HistoryFilter,
  } from './room-history-export.js';

  interface ScopePicker {
    rooms: { id: string; name: string }[];
    selectRoom: (id: string) => void;
    readLocal: Rpc['timeline']['historyLocal'];
    roomName: (id: string) => string;
    jump: (roomId: string, eventId: string) => void;
  }

  let { browserBack = false, scope }: { browserBack?: boolean; scope?: ScopePicker } = $props();
  const compactDates = new MediaQuery('(width <= 36rem)');
  const filtersId = $props.id();
  let filtersExpanded = $state(false);
  let filterSummary = $state<HTMLButtonElement>();
  const filtersCollapsed = $derived(compactDates.current && !filtersExpanded);
  // Only the launcher takes space in the search header. The dialog opens in
  // the browser top layer, outside the search layout.
  const source = getContext<RoomHistoryExportContext | undefined>(HISTORY_EXPORT_CONTEXT);
  const allRooms = $derived(Boolean(scope && !source?.roomId()));
  let loadedCache = new HistoryExportCache();
  let loadedRecords = $state.raw<readonly ExportedMessage[]>([]);
  let queryRecords = $state.raw<readonly ExportedMessage[]>([]);
  let loadedCursor = $state.raw<HistoryCacheCursor | null>(null);
  let loadedCacheReading = $state(false);
  let cachedQueryReading = $state(false);
  let sessionOnlyCache = $state(false);
  const loadedPreviews = new SvelteMap<string, TimelineItemView>();
  const queryPreviews = new SvelteMap<string, TimelineItemView>();
  let confirmClear = $state(false);
  let clearing = $state(false);
  let clearCutoff = $state<number | null>(null);
  const filters = $state<HistoryFilter>({
    query: '',
    senderId: '',
    after: '',
    before: '',
    category: 'all',
  });
  let result = $state<'loaded' | 'pending' | 'reading' | 'complete' | 'partial'>('loaded');
  let hasUndecryptableEvents = $state(false);
  let feedback = $state('');
  let requestId = 0;
  let rate = $state<HistoryRate>(0);
  let exporting = $state(false);
  let reading: AbortController | undefined;
  const pacer = new HistoryPacer();

  function invalidate(): number {
    reading?.abort();
    reading = undefined;
    exporting = false;
    return ++requestId;
  }

  let queryUsesCache = false;
  let flushQuery: (() => void) | undefined;
  let visibleCount = $state(100);
  let dialog = $state<HTMLDialogElement | undefined>(undefined);
  let historyOpen = $state(false);
  let messageArea = $state<HTMLElement | undefined>(undefined);
  let senderOptionsOpen = $state(false);
  let typeOptionsOpen = $state(false);
  let reader = $state.raw<{
    roomId: string;
    attachment: Pick<HistoryAttachment, 'event_id' | 'file' | 'hit'>;
    query: string;
  } | null>(null);
  let searchTextAttachments = $state(false);
  const files = new SvelteMap<string, HistoryAttachment>();
  let fileStatus = $state('');
  let fileRequest = $state.raw<AbortController | null>(null);
  let downloading = $state(false);
  const missingFiles = $derived([...files.values()].filter((file) => !file.cached));

  holdOverlayBack(() => browserBack && historyOpen, closeHistory);
  holdOverlayBack(
    () => browserBack && reader !== null,
    () => (reader = null)
  );
  holdOverlayBack(
    () => browserBack && historyOpen && (senderOptionsOpen || typeOptionsOpen),
    closeFilterOptions
  );

  $effect(() => {
    if (!historyOpen || !compactDates.current || filtersCollapsed) closeFilterOptions();
  });

  function closeFilterOptions(): void {
    senderOptionsOpen = false;
    typeOptionsOpen = false;
  }

  // sable-custom: restore chat-history export after media preview
  // The native <dialog> lives above the Sable media viewer's overlay. Temporarily
  // close it for media viewing, then reopen it with the same filters and scroll.
  let resumeHistoryAfterMedia = $state(false);
  let exportMediaViewerOpened = $state(false);
  let resumeHistoryScrollTop = 0;

  function openSableMediaAndRestoreExportDialog(eventId: string): void {
    if (!source) return;
    resumeHistoryScrollTop = messageArea?.scrollTop ?? 0;
    resumeHistoryAfterMedia = true;
    exportMediaViewerOpened = false;
    if (dialog?.open) dialog.close();
    mediaViewerState.open(eventId, previewItems, (target) => {
      closeHistory();
      source.jumpToMessage(target);
    });
  }

  $effect(() => {
    const viewerOpen = mediaViewerState.eventId !== null;
    if (!resumeHistoryAfterMedia) return;
    if (viewerOpen) {
      exportMediaViewerOpened = true;
      return;
    }
    if (!exportMediaViewerOpened) return;

    void (async () => {
      // The next task waits for Escape/close to finish; tick alone can run
      // before the browser has processed the key's default action.
      await tick();
      await new Promise<void>((resolve) => window.setTimeout(resolve, 0));
      if (!resumeHistoryAfterMedia || mediaViewerState.eventId !== null || !dialog?.isConnected)
        return;
      try {
        if (!dialog.open) dialog.showModal();
        await tick();
        if (messageArea) messageArea.scrollTop = resumeHistoryScrollTop;
      } finally {
        resumeHistoryAfterMedia = false;
        exportMediaViewerOpened = false;
      }
    })();
  });
  let formatMenuOpen = $state(false);
  const L = {
    previewImage: '预览图片',
    previewVideo: '预览视频',
    viewFile: '查看文件消息',
    previewHint: '点击使用 Sable 预览',
    openLink: '打开链接',
    loadedScope: '已读取历史（按当前筛选条件）',
    partialScope: '仅含已读取且符合筛选条件的记录',
    missingOlder: '较早的记录尚未读完',
    missingNewer: '尚未读到最新的记录',
    undecryptableEvents: '有加密事件无法解密，未纳入结果',
  } as const;

  const types: { value: HistoryCategory; label: string }[] = [
    { value: 'all', label: '全部消息' },
    { value: 'file', label: '文件' },
    { value: 'media', label: '图片与视频' },
    { value: 'link', label: '含链接' },
  ];
  let referenceDay = $state(startOfDay(Date.now()));
  let presets = $derived(
    [
      { label: '今天', firstDay: 0, lastDay: 0 },
      { label: '昨天', firstDay: -1, lastDay: -1 },
      { label: '最近 7 天', firstDay: -6, lastDay: 0 },
    ].map(({ label, firstDay, lastDay }) => ({
      label,
      after: `${scheduleInputs(startOfDay(referenceDay, firstDay)).date}T00:00`,
      before: `${scheduleInputs(startOfDay(referenceDay, lastDay)).date}T23:59`,
    }))
  );
  let hasDates = $derived(Boolean(filters.after || filters.before));
  const dateSummary = $derived.by(() => {
    const start = filters.after.replace('T', ' ');
    const end = filters.before.replace('T', ' ');
    if (!start && !end) return '不限日期';
    if (!start) return `截至 ${end}`;
    if (!end) return `从 ${start} 起`;
    return `${start} – ${start.slice(0, 10) === end.slice(0, 10) ? end.slice(11) : end}`;
  });
  const showCollapsedStatus = $derived(
    result === 'pending' ||
      result === 'reading' ||
      result === 'partial' ||
      hasUndecryptableEvents ||
      sessionOnlyCache
  );
  let records = $derived(result === 'loaded' ? loadedRecords : queryRecords);
  const messageMatches = $derived(filterHistory(records, filters));
  const matching = $derived.by(() => {
    if (!searchTextAttachments) return messageMatches;
    const hits = fileEvents.filter((item) => files.get(item.eventId)?.hit);
    if (!hits.length) return messageMatches;
    return mergeHistory(
      messageMatches.filter((item) => !files.get(item.eventId)?.hit),
      hits
    );
  });
  let visibleMessages = $derived(matching.slice(Math.max(0, matching.length - visibleCount)));
  let people = $derived(historySenders(records));
  function historySenders(items: readonly ExportedMessage[]) {
    // eslint-disable-next-line svelte/prefer-svelte-reactivity -- temporary map, only the sorted array escapes
    const names = new Map<string, string>();
    for (const item of items) names.set(item.senderId, item.senderName);
    return [...names].sort((a, b) => a[1].localeCompare(b[1], 'zh-CN'));
  }

  const senderOptions = $derived([
    { value: '', label: '全部成员' },
    ...(filters.senderId && !people.some(([id]) => id === filters.senderId)
      ? [{ value: filters.senderId, label: filters.senderId }]
      : []),
    ...people.map(([value, label]) => ({ value, label })),
  ]);
  let historyGaps = $derived(
    result === 'loaded'
      ? [!source?.reachesStart() && L.missingOlder, !source?.reachesLatest() && L.missingNewer]
          .filter(Boolean)
          .join('；')
      : result === 'partial' || cachedQueryReading
        ? hasDates
          ? '所选时段未读完'
          : '全部历史未读完'
        : ''
  );
  let exportLabel = $derived(
    result === 'loaded'
      ? '导出已载入记录'
      : result === 'partial'
        ? '仅导出已读取结果'
        : `导出 ${matching.length} 条`
  );
  let canExport = $derived(
    !exporting &&
      !clearing &&
      result !== 'reading' &&
      !cachedQueryReading &&
      !fileRequest &&
      matching.length > 0
  );

  const fileRecords = $derived(records.filter((item) => item.category === 'file'));
  const fileEvents = $derived(
    filterHistory(fileRecords, {
      category: filters.category,
      senderId: filters.senderId,
      after: filters.after,
      before: filters.before,
      query: '',
    })
  );

  $effect(() => {
    files.clear();
    fileStatus = '';
    if (
      !historyOpen ||
      allRooms ||
      !source ||
      !searchTextAttachments ||
      result === 'reading' ||
      clearing ||
      !fileEvents.length
    )
      return;
    const room = source.roomId();
    const ids = fileEvents.map((item) => item.eventId);
    const query = filters.query.trim();
    const request = new AbortController();
    fileRequest = request;
    const timer = setTimeout(
      () => {
        void readFiles(room, ids, query, request, false);
      },
      query ? 180 : 0
    );
    return () => {
      clearTimeout(timer);
      fileRequest?.abort();
      fileRequest = null;
      downloading = false;
    };
  });

  async function readFiles(
    room: string,
    ids: string[],
    query: string,
    request: AbortController,
    download: boolean
  ): Promise<void> {
    if (!source) return;
    const step = download ? 1 : 100;
    try {
      for (let index = 0; index < ids.length; index += step) {
        if (request.signal.aborted) return;
        fileStatus = download
          ? `正在补读文本附件 · ${index + 1}/${ids.length}`
          : '正在查找本地文本附件…';
        const params = {
          room_id: room,
          event_ids: ids.slice(index, index + step),
          query,
          download,
        };
        const response = download
          ? await pacer.read(
              rate,
              request.signal,
              () => source.readAttachments(params),
              (wait) => {
                fileStatus = `服务器限速，等待 ${Math.ceil(wait / 1000)} 秒后继续补读附件…`;
              }
            )
          : await source.readAttachments(params);
        if (!response || request.signal.aborted) return;
        for (const file of response.items) files.set(file.event_id, file);
      }
      fileStatus =
        download && missingFiles.length ? `${missingFiles.length} 个文本附件未能读取` : '';
    } catch {
      if (!request.signal.aborted) fileStatus = '文本附件读取未完成';
    } finally {
      if (fileRequest === request) {
        fileRequest = null;
        downloading = false;
      }
    }
  }

  function downloadMissing(): void {
    if (!source) return;
    const request = new AbortController();
    fileRequest = request;
    downloading = true;
    void readFiles(
      source.roomId(),
      missingFiles.map((file) => file.event_id),
      filters.query.trim(),
      request,
      true
    );
  }

  $effect(() => {
    if (!historyOpen || !source || allRooms || result !== 'loaded') return;
    loadedRecords = loadedCache.collect(currentHistoryItems(), nameMap(source.members()));
  });

  onDestroy(() => {
    invalidate();
  });

  async function openHistory(): Promise<void> {
    if (!dialog || dialog.open) return;
    referenceDay = startOfDay(Date.now());
    filtersExpanded = false;
    const serial = invalidate();
    if (result === 'loaded') {
      loadedCursor = null;
      loadedCache = new HistoryExportCache();
      loadedPreviews.clear();
    }
    dialog.showModal();
    historyOpen = true;
    await tick();
    if (messageArea) messageArea.scrollTop = messageArea.scrollHeight;
    if (!source || allRooms || result === 'pending' || serial !== requestId) return;
    if (result === 'loaded') {
      await loadCachedWindow(serial);
      await tick();
      if (serial === requestId && messageArea) messageArea.scrollTop = messageArea.scrollHeight;
      return;
    }
    if (!queryUsesCache) return;
    cachedQueryReading = true;
    const cache = new HistoryExportCache();
    const names = nameMap(source.members());
    const previews = new SvelteMap<string, TimelineItemView>();
    let hasUnreadable = false;
    try {
      const refreshed = await readCachedPages(
        filters.after ? parseHistoryBoundary(filters.after, false) : null,
        filters.before ? parseHistoryBoundary(filters.before, true) : null,
        serial,
        (items, unreadable) => {
          cache.stage(items, names);
          collectPreviews(previews, items);
          hasUnreadable = unreadable;
        }
      );
      if (!refreshed || serial !== requestId) return;
      queryRecords = cache.publish();
      queryPreviews.clear();
      for (const [id, preview] of previews) queryPreviews.set(id, preview);
      hasUndecryptableEvents = hasUnreadable;
    } finally {
      if (serial === requestId) cachedQueryReading = false;
    }
  }

  async function changeRoom(roomId: string): Promise<void> {
    if (!scope || !source || source.roomId() === roomId) return;
    const serial = invalidate();
    flushQuery = undefined;
    closeFilterOptions();
    filtersExpanded = false;
    formatMenuOpen = false;
    confirmClear = false;
    clearing = false;
    feedback = '';
    clearCutoff = null;
    loadedCursor = null;
    sessionOnlyCache = false;
    hasUndecryptableEvents = false;
    loadedCacheReading = false;
    cachedQueryReading = false;
    loadedCache = new HistoryExportCache();
    loadedPreviews.clear();
    queryPreviews.clear();
    queryRecords = [];
    Object.assign(filters, { query: '', senderId: '', category: 'all', after: '', before: '' });
    result = 'loaded';
    visibleCount = 100;
    scope.selectRoom(roomId);
    loadedRecords = roomId
      ? loadedCache.collect(currentHistoryItems(), nameMap(source.members()))
      : [];
    if (!roomId) return;
    await loadCachedWindow(serial);
    await tick();
    if (serial === requestId && messageArea) messageArea.scrollTop = messageArea.scrollHeight;
  }

  async function loadCachedWindow(serial: number): Promise<void> {
    if (!source || loadedCacheReading) return;
    loadedCacheReading = true;
    const cursor = loadedCursor;
    try {
      const page = await source.readCache({
        room_id: source.roomId(),
        after: null,
        before: null,
        cursor,
      });
      if (serial !== requestId) return;
      sessionOnlyCache = page.session_only === true;
      const cutoff = page.clear_cutoff ?? null;
      if (cutoff !== clearCutoff) {
        clearCutoff = cutoff;
        loadedCache = new HistoryExportCache();
        loadedPreviews.clear();
        loadedCache.collect(currentHistoryItems(), nameMap(source.members()));
      }
      loadedRecords = loadedCache.collect(page.items, nameMap(source.members()));
      collectPreviews(loadedPreviews, page.items);
      loadedCursor = page.cursor;
      if (!cursor) hasUndecryptableEvents = page.has_undecryptable_events;
    } catch (error) {
      if (serial === requestId)
        console.warn('[sable history] Could not read cached history', error);
    } finally {
      if (serial === requestId) loadedCacheReading = false;
    }
  }

  async function readCachedPages(
    after: number | null,
    before: number | null,
    serial: number,
    append: (items: readonly TimelineItemView[], unreadable: boolean, publish: boolean) => void
  ): Promise<boolean> {
    if (!source) return false;
    let cursor: HistoryCacheCursor | null = null;
    let unreadable = false;
    let slice = performance.now();
    let lastUpdate = -Infinity;
    // eslint-disable-next-line svelte/prefer-svelte-reactivity -- local cursor guard
    const seen = new Set<string>();
    do {
      const response: Awaited<ReturnType<Rpc['timeline']['historyCache']>> | null = await source
        .readCache({ room_id: source.roomId(), after, before, cursor })
        .catch((error: unknown) => {
          if (serial === requestId)
            console.warn('[sable history] Could not read cached history', error);
          return null;
        });
      if (!response || serial !== requestId) return false;
      sessionOnlyCache = response.session_only === true;
      unreadable ||= response.has_undecryptable_events;
      cursor = response.cursor;
      const now = performance.now();
      const publish = !cursor || now - lastUpdate >= 200;
      append(response.items, unreadable, publish);
      if (publish) lastUpdate = now;
      if (cursor) {
        const token = JSON.stringify([cursor.timestamp, cursor.event_id]);
        if (seen.has(token)) return false;
        seen.add(token);
        if (performance.now() - slice >= 10) {
          await historyYield();
          if (serial !== requestId) return false;
          slice = performance.now();
        }
      }
    } while (cursor);
    return true;
  }

  async function clearHistory(): Promise<void> {
    if (!source || clearing) return;
    invalidate();
    clearing = true;
    confirmClear = false;
    loadedCacheReading = false;
    cachedQueryReading = false;
    try {
      await source.clearCache({ room_id: source.roomId() });
      clearCutoff = Date.now();
      loadedCache = new HistoryExportCache();
      loadedRecords = [];
      loadedPreviews.clear();
      loadedCursor = null;
      queryRecords = [];
      queryPreviews.clear();
      hasUndecryptableEvents = false;
      result = filters.after || filters.before ? 'pending' : 'loaded';
      formatMenuOpen = false;
      feedback = '已清除本房间的历史和搜索缓存。';
    } catch (error) {
      console.warn('[sable history] Could not clear history', error);
      feedback = '无法清除缓存。';
    } finally {
      clearing = false;
    }
  }

  function stopReading(): void {
    if (result !== 'reading') return;
    flushQuery?.();
    flushQuery = undefined;
    invalidate();
    result = 'partial';
    feedback = '';
  }

  function closeHistory(): void {
    reader = null;
    stopReading();
    invalidate();
    confirmClear = false;
    loadedCacheReading = false;
    cachedQueryReading = false;
    historyOpen = false;
    resumeHistoryAfterMedia = false;
    formatMenuOpen = false;
    dialog?.close();
  }

  function previewItems(): readonly TimelineItemView[] {
    const byId = new Map(result === 'loaded' ? loadedPreviews : queryPreviews);
    if (result === 'loaded') {
      collectPreviews(byId, currentHistoryItems());
    }
    return [...byId.values()].filter(previewId).sort((a, b) => a.timestamp - b.timestamp);
  }

  function currentHistoryItems(): readonly TimelineItemView[] {
    const timeline = source?.timelineItems() ?? [];
    const cutoff = clearCutoff;
    return cutoff === null ? timeline : timeline.filter((item) => item.timestamp > cutoff);
  }

  function collectPreviews(
    media: Map<string, TimelineItemView>,
    items: readonly TimelineItemView[],
    removed: readonly string[] = []
  ): void {
    for (const item of items) {
      if (!item.event_id) continue;
      if (previewId(item) || (item.content.kind === 'file' && readableFile(item.content))) {
        media.set(item.event_id, item);
      }
      if (item.content.kind === 'redacted') media.delete(item.event_id);
    }
    for (const eventId of removed) media.delete(eventId);
  }

  function previewId(item: TimelineItemView): string | null {
    if (!item.event_id) return null;
    const content = item.content;
    if (content.kind === 'gallery') {
      const index = content.items.findIndex(
        (attachment) =>
          (attachment.kind === 'image' || attachment.kind === 'video') && attachment.source
      );
      return index < 0 ? null : galleryItemId(item.event_id, index);
    }
    if (
      (content.kind === 'image' || content.kind === 'sticker' || content.kind === 'video') &&
      content.source
    ) {
      return item.event_id;
    }
    return null;
  }

  function jumpToOriginal(eventId: string): void {
    if (!source) return;
    closeHistory();
    source.jumpToMessage(eventId);
  }

  function previewOriginal(eventId: string, kind: 'file' | 'media'): void {
    if (!source) return;
    const preview =
      result === 'loaded'
        ? (currentHistoryItems().find((item) => item.event_id === eventId) ??
          loadedPreviews.get(eventId))
        : queryPreviews.get(eventId);
    const target = kind === 'media' && preview && previewId(preview);
    if (target) {
      formatMenuOpen = false;
      openSableMediaAndRestoreExportDialog(target);
      return;
    }
    const file = preview?.content;
    if (kind === 'file' && file?.kind === 'file' && readableFile(file)) {
      reader = {
        roomId: source.roomId(),
        attachment: { event_id: eventId, file, hit: null },
        query: '',
      };
      return;
    }
    jumpToOriginal(eventId);
  }

  async function revealEarlierMessages(trigger: 'scroll' | 'preview' | 'cache'): Promise<void> {
    const panel = messageArea;
    if (!panel || (trigger === 'scroll' && panel.scrollTop > 80)) return;
    const heightBefore = panel.scrollHeight;
    if (
      result === 'loaded' &&
      loadedCursor &&
      (trigger === 'cache' || (trigger === 'scroll' && visibleCount >= matching.length))
    ) {
      await loadCachedWindow(requestId);
    }
    if (visibleCount < matching.length) {
      visibleCount = Math.min(matching.length, visibleCount + 100);
    }
    await tick();
    if (panel.isConnected) panel.scrollTop += panel.scrollHeight - heightBefore;
  }

  function selectDates(after: string, before: string): void {
    referenceDay = startOfDay(Date.now());
    if (filters.after === after && filters.before === before) return;
    filters.after = after;
    filters.before = before;
    invalidate();
    flushQuery = undefined;
    queryRecords = [];
    queryPreviews.clear();
    hasUndecryptableEvents = false;
    cachedQueryReading = false;
    loadedCacheReading = false;
    result = after || before ? 'pending' : 'loaded';
    visibleCount = 100;
    feedback = '';
    formatMenuOpen = false;
  }

  function selectPreset(index: number): void {
    referenceDay = startOfDay(Date.now());
    selectDates(presets[index].after, presets[index].before);
    if (filtersCollapsed && result !== 'reading') void queryHistory();
  }

  async function queryHistory(): Promise<void> {
    if (!source) return;
    const after = filters.after ? parseHistoryBoundary(filters.after, false) : null;
    const before = filters.before ? parseHistoryBoundary(filters.before, true) : null;
    if ((filters.after && after === null) || (filters.before && before === null)) {
      feedback = '请选择有效的日期和时间。';
      return;
    }
    if (after !== null && before !== null && after > before) {
      feedback = '开始时间不能晚于结束时间。';
      return;
    }
    if (compactDates.current && filtersExpanded) {
      filtersExpanded = false;
      filterSummary?.focus();
    }
    const lower = after === null ? null : Math.max(0, after);
    const upper = before === null ? null : Math.max(0, before);
    const serial = invalidate();
    const roomId = source.roomId();
    const cache = new HistoryExportCache();
    const names = nameMap(source.members());
    const controller = new AbortController();
    reading = controller;
    const speed = rate;
    flushQuery = () => {
      queryRecords = cache.publish();
    };
    let cursor: HistoryPageCursor | null = null;
    queryRecords = [];
    queryPreviews.clear();
    hasUndecryptableEvents = false;
    loadedCacheReading = false;
    cachedQueryReading = false;
    queryUsesCache = false;
    result = 'reading';
    visibleCount = 100;
    feedback = '';
    formatMenuOpen = false;

    try {
      const useCache = await readCachedPages(lower, upper, serial, (items, unreadable, publish) => {
        cache.stage(items, names);
        if (publish) queryRecords = cache.publish();
        collectPreviews(queryPreviews, items);
        hasUndecryptableEvents = unreadable;
      });
      if (serial !== requestId) return;
      queryUsesCache = useCache;
      const results = useCache ? cache : new HistoryExportCache();
      flushQuery?.();
      let lastUpdate = -Infinity;
      let slice = performance.now();
      // eslint-disable-next-line svelte/prefer-svelte-reactivity -- cursor tracking is local to this request
      const seen = new Set<string>();
      for (;;) {
        if (serial !== requestId) return;
        const params: Parameters<Rpc['timeline']['historyPage']>[0] = {
          room_id: roomId,
          after: lower,
          before: upper,
          cursor,
          use_cache: useCache,
        };
        const response = await pacer.read(
          speed,
          controller.signal,
          () => source.readPage(params),
          (ms) => {
            if (serial !== requestId) return;
            feedback = `服务器限速，等待 ${Math.ceil(ms / 1000)} 秒后重试…`;
          }
        );
        if (!response || serial !== requestId) return;
        feedback = '';
        if (cursor === null) {
          if (!useCache) {
            queryRecords = [];
            queryPreviews.clear();
            hasUndecryptableEvents = false;
          }
          flushQuery = () => {
            queryRecords = results.publish();
          };
        }
        hasUndecryptableEvents =
          response.remaining_undecryptable_events ??
          (hasUndecryptableEvents || response.has_undecryptable_events);
        const removed = response.removed ?? [];
        results.stage(response.items, names);
        if (removed.length)
          results.stage(
            removed.map((event_id) => ({ event_id, content: { kind: 'redacted' } })),
            names
          );
        collectPreviews(queryPreviews, response.items, removed);
        if (!response.cursor) {
          result = 'complete';
          return;
        }
        const token = JSON.stringify(response.cursor);
        if (seen.has(token)) break;
        seen.add(token);
        cursor = response.cursor;
        if (performance.now() - lastUpdate >= 500 || removed.length) {
          lastUpdate = performance.now();
          flushQuery?.();
        }
        if (performance.now() - slice >= 10) {
          await historyYield();
          slice = performance.now();
        }
      }
      result = 'partial';
    } catch (error) {
      if (serial !== requestId) return;
      console.warn('[sable history] Could not read history', error);
      feedback = '未能读完历史，请稍后重新查询。';
      result = 'partial';
    } finally {
      if (serial === requestId) {
        flushQuery?.();
        flushQuery = undefined;
        reading = undefined;
      }
    }
  }

  async function exportHistory(format: HistoryExportFormat): Promise<void> {
    formatMenuOpen = false;
    if (!source || !canExport) return;
    const items = matching;
    const period = hasDates
      ? `${filters.after.replace('T', ' ') || '最早可读记录'} 至 ${filters.before.replace('T', ' ') || '查询时刻'}`
      : '';
    const partial =
      Boolean(historyGaps) ||
      hasUndecryptableEvents ||
      (result === 'loaded' && loadedCursor !== null);
    const scope = [
      partial ? L.partialScope : L.loadedScope,
      historyGaps,
      result === 'loaded' && loadedCursor && '还有本地缓存尚未载入',
      hasUndecryptableEvents && L.undecryptableEvents,
      period,
    ]
      .filter(Boolean)
      .join('；');
    const roomName = source.roomName();
    const serial = requestId;
    const room = source.roomId();
    const current = () => serial === requestId && source.roomId() === room && items === matching;
    try {
      let data: string | BlobPart[] | null;
      if (items.length <= 1024) {
        const encode =
          format === 'txt'
            ? createHistoryText
            : format === 'md'
              ? createHistoryMarkdown
              : createHistoryHtml;
        data = encode(roomName, room, items, scope);
      } else {
        exporting = true;
        feedback = '正在生成文件…';
        data = await historyFileParts(format, roomName, room, items, scope, current);
      }
      if (serial !== requestId) return;
      if (!data || !current()) {
        feedback = '结果已改变，已取消导出。';
        return;
      }
      saveHistoryFile(roomName, format, data);
      feedback = `已导出 ${items.length} 条 ${format.toUpperCase()}${partial ? '（部分历史）' : ''}`;
    } catch {
      if (serial === requestId) feedback = '文件生成失败，请缩小时间范围重试。';
    } finally {
      if (serial === requestId) exporting = false;
    }
  }
</script>

{#if source}
  <div class="history-launch-container">
    <button
      type="button"
      class="history-launch"
      onclick={() => void openHistory()}
      title="查看及导出聊天记录"
      aria-label="查看及导出聊天记录">聊天记录</button
    >
  </div>

  <dialog
    bind:this={dialog}
    class="history-dialog"
    aria-labelledby="history-dialog-title"
    oncancel={(event) => {
      if (reader) {
        event.preventDefault();
        reader = null;
        return;
      }
      if (senderOptionsOpen || typeOptionsOpen) {
        event.preventDefault();
        closeFilterOptions();
        return;
      }
      closeHistory();
    }}
  >
    <div class="dialog-grid" inert={reader !== null}>
      <header class="dialog-header">
        <div class="dialog-heading">
          <h2 id="history-dialog-title">聊天记录</h2>
          {#if scope}
            <select
              class="scope-select"
              aria-label="房间"
              value={source.roomId()}
              disabled={clearing}
              onchange={(event) => void changeRoom(event.currentTarget.value)}
            >
              <option value="">全部房间</option>
              {#each scope.rooms as room (room.id)}
                <option value={room.id}>{room.name}</option>
              {/each}
            </select>
          {:else}
            <span class="room-name">{source.roomName()}</span>
          {/if}
        </div>
        <button type="button" class="close-button" aria-label="关闭聊天记录" onclick={closeHistory}
          >×</button
        >
      </header>

      {#if allRooms && scope}
        {#if historyOpen}
          <LocalHistoryResults
            readPage={scope.readLocal}
            roomName={scope.roomName}
            preview={(roomId, attachment, query) => (reader = { roomId, attachment, query })}
            jump={(roomId, eventId) => {
              closeHistory();
              scope?.jump(roomId, eventId);
            }}
          />
        {/if}
      {:else}
        <div>
          {#if compactDates.current}
            <button
              bind:this={filterSummary}
              class="filter-summary"
              type="button"
              aria-controls={filtersId}
              aria-expanded={filtersExpanded}
              aria-label={`日期与筛选：${dateSummary}`}
              onclick={() => (filtersExpanded = !filtersExpanded)}
            >
              <span>{dateSummary}</span>
              <span class="summary-toggle">
                筛选
                <span class="summary-chevron" class:expanded={filtersExpanded} aria-hidden="true">
                  <CaretDownIcon size={16} />
                </span>
              </span>
            </button>
            <div class="compact-date-actions">
              {@render datePresets()}
              {#if filtersExpanded}
                {@render queryAction()}
              {/if}
            </div>
          {/if}
          <div class="dialog-filters" class:collapsed={filtersCollapsed}>
            <div class="filter-fields" id={filtersId} hidden={filtersCollapsed}>
              {#if !filtersCollapsed}
                <div class="date-controls">
                  {#if !compactDates.current}
                    {@render datePresets()}
                  {/if}
                  <div class="date-filters">
                    <RoomHistoryDateTimePicker
                      label="开始时间"
                      value={filters.after}
                      onChange={(next) => selectDates(next, filters.before)}
                    />
                    <RoomHistoryDateTimePicker
                      label="结束时间"
                      value={filters.before}
                      onChange={(next) => selectDates(filters.after, next)}
                      alignEnd
                      upperBound
                    />
                    {#if !compactDates.current}
                      {@render queryAction()}
                    {/if}
                  </div>
                </div>
                <div class="search-filters">
                  <label
                    >搜索聊天记录
                    <input
                      type="search"
                      placeholder="搜索发送者或消息内容"
                      bind:value={filters.query}
                    />
                  </label>
                  <label>
                    发送者
                    {#if compactDates.current && dialog}
                      <Select
                        aria-label="发送者"
                        items={senderOptions}
                        bind:value={filters.senderId}
                        bind:dropdownOpen={senderOptionsOpen}
                        portalTo={dialog}
                      />
                    {:else}
                      <select bind:value={filters.senderId}>
                        {#each senderOptions as sender (sender.value)}
                          <option value={sender.value}>{sender.label}</option>
                        {/each}
                      </select>
                    {/if}
                  </label>
                  <label>
                    消息类型
                    {#if compactDates.current && dialog}
                      <Select
                        aria-label="消息类型"
                        items={types}
                        bind:value={filters.category}
                        bind:dropdownOpen={typeOptionsOpen}
                        portalTo={dialog}
                      />
                    {:else}
                      <select bind:value={filters.category}>
                        {#each types as type (type.value)}
                          <option value={type.value}>{type.label}</option>
                        {/each}
                      </select>
                    {/if}
                  </label>
                  <label>
                    补读速率
                    <select
                      value={rate}
                      onchange={(event) => (rate = historyRates[event.currentTarget.selectedIndex])}
                      disabled={result === 'reading' || downloading}
                      aria-label="服务器补读速率"
                      title="仅限制服务器补读请求，每次最多请求 100 条消息或一个文本附件。本地缓存不受影响。"
                    >
                      {#each historyRates as speed (speed)}
                        <option value={speed}>{speed ? `${speed} 页/秒` : '自动（串行）'}</option>
                      {/each}
                    </select>
                  </label>
                </div>
                <label class="attachment-search">
                  <input type="checkbox" bind:checked={searchTextAttachments} />
                  搜索文本附件内容（.md、.txt）
                </label>
              {/if}
            </div>
            <div
              class="history-feedback"
              class:compact-status={filtersCollapsed && showCollapsedStatus}
            >
              <div
                class="history-stat"
                class:screen-reader-only={filtersCollapsed && !showCollapsedStatus}
                role="status"
              >
                {#if cachedQueryReading || loadedCacheReading}
                  正在读取本地缓存
                {:else if result === 'pending'}
                  查询后显示所选时段的记录
                {:else if result === 'reading'}
                  正在读取历史 · 已读取 {records.length} 条
                {:else if result === 'partial'}
                  {historyGaps} · 符合筛选条件 {matching.length} 条
                {:else if result === 'complete'}
                  查询完成 · {hasUndecryptableEvents ? '可读' : '共'}
                  {records.length} 条{matching.length === records.length
                    ? ''
                    : ` · 符合筛选条件 ${matching.length} 条`}
                {:else}
                  已载入 {records.length} 条 · 符合筛选条件 {matching.length} 条{historyGaps
                    ? ` · ${historyGaps}`
                    : ''}
                {/if}
                {hasUndecryptableEvents ? ` · ${L.undecryptableEvents}` : ''}
                {sessionOnlyCache ? ' · 缓存仅在当前会话内保留' : ''}
              </div>
              {#if filtersCollapsed && result === 'reading'}
                <button class="action compact-stop" type="button" onclick={stopReading}
                  >停止读取</button
                >
              {/if}
            </div>
          </div>
        </div>

        <section
          class="message-area"
          bind:this={messageArea}
          onscroll={() => void revealEarlierMessages('scroll')}
          aria-label="聊天记录列表"
        >
          {#if result === 'loaded' && loadedCursor}
            <button
              class="action"
              type="button"
              disabled={loadedCacheReading}
              onclick={() => void revealEarlierMessages('cache')}
            >
              显示更多本地缓存
            </button>
          {/if}
          {#if matching.length === 0}
            {#if result !== 'pending' && result !== 'reading'}
              <div class="empty-history">
                {result === 'partial' && records.length === 0
                  ? '尚未读取到记录，可重新查询。'
                  : hasUndecryptableEvents
                    ? '当前筛选条件下没有可显示的聊天记录。'
                    : '当前筛选条件下没有聊天记录。'}
              </div>
            {/if}
          {:else}
            {#if matching.length > visibleMessages.length}
              <button
                class="action earlier-messages"
                type="button"
                onclick={() => void revealEarlierMessages('preview')}
              >
                查看更早的记录（剩余 {matching.length - visibleMessages.length} 条）
              </button>
            {/if}
            {#each visibleMessages as item (item.eventId)}
              <article class="history-message">
                <div class="message-heading">
                  <strong title={item.senderId}>{item.senderName}</strong>
                  <div class="message-actions">
                    <time>{dateTime(item.timestamp)}</time>
                    <button
                      type="button"
                      class="jump-message"
                      onclick={() => jumpToOriginal(item.eventId)}
                    >
                      跳转到消息
                    </button>
                  </div>
                </div>
                {#if item.category === 'image' || item.category === 'video'}
                  <button
                    type="button"
                    class="media-preview"
                    onclick={() => previewOriginal(item.eventId, 'media')}
                    aria-label={item.category === 'image' ? L.previewImage : L.previewVideo}
                  >
                    <span class="preview-icon" aria-hidden="true"
                      >{item.category === 'image' ? '\u25a3' : '\u25b6'}</span
                    >
                    <span class="preview-description">
                      <strong>{item.category === 'image' ? L.previewImage : L.previewVideo}</strong>
                      <span class="preview-name">{item.body}</span>
                      <small>{L.previewHint}</small>
                    </span>
                  </button>
                {:else if item.category === 'file'}
                  {@const attachment = files.get(item.eventId)}
                  <button
                    type="button"
                    class="media-preview file-preview"
                    onclick={() => {
                      if (!attachment) return previewOriginal(item.eventId, 'file');
                      reader = { roomId: source.roomId(), attachment, query: filters.query.trim() };
                    }}
                  >
                    <span class="preview-icon" aria-hidden="true">▤</span>
                    <span class="preview-description">
                      <strong>{attachment ? attachment.file.filename : L.viewFile}</strong>
                      {#if attachment?.hit}
                        <span class="preview-name">{attachment.hit.snippet}</span>
                      {:else if item.body !== attachment?.file.filename}
                        <span class="preview-name">{item.body}</span>
                      {/if}
                    </span>
                  </button>
                {:else}
                  <div class="message-content">{item.body}</div>
                {/if}
                {#if item.links.length}
                  <div class="link-cards">
                    {#each item.links as link (link)}
                      <a
                        href={link}
                        target="_blank"
                        rel="external noopener noreferrer"
                        class="link-preview"
                        title={link}
                      >
                        <span class="link-icon" aria-hidden="true">↗</span>
                        <span><strong>{L.openLink}</strong><small>{link}</small></span>
                      </a>
                    {/each}
                  </div>
                {/if}
              </article>
            {/each}
          {/if}
        </section>

        <footer class="dialog-footer">
          <div class="feedback-line" role="status">{fileStatus || feedback}</div>
          <div class="dialog-actions">
            {#if downloading}
              <button
                class="action"
                type="button"
                onclick={() => {
                  fileRequest?.abort();
                  fileRequest = null;
                  downloading = false;
                  fileStatus = '已停止补读文本附件';
                }}>停止补读附件</button
              >
            {:else if missingFiles.length}
              <button
                class="action"
                type="button"
                disabled={Boolean(fileRequest)}
                title="从服务器下载当前筛选范围内尚未缓存的 TXT、MD 文件，在本机建立索引"
                onclick={downloadMissing}>补读文本附件（{missingFiles.length}）</button
              >
            {/if}
            {#if confirmClear}
              <button class="action" type="button" onclick={() => (confirmClear = false)}
                >取消</button
              >
              <button class="action" type="button" onclick={() => void clearHistory()}
                >确认清除本房间的历史和搜索缓存</button
              >
            {:else}
              <button
                class="action"
                type="button"
                disabled={clearing || result === 'reading'}
                onclick={() => (confirmClear = true)}
              >
                清除缓存
              </button>
            {/if}
            <div class="format-menu-wrap">
              <button
                class="action primary"
                type="button"
                disabled={!canExport}
                aria-expanded={formatMenuOpen && canExport}
                onclick={() => (formatMenuOpen = !formatMenuOpen)}>{exportLabel} ▾</button
              >
              {#if formatMenuOpen && canExport}
                <div class="format-menu" role="group" aria-label="导出格式">
                  <button type="button" onclick={() => void exportHistory('txt')}>TXT (.txt)</button
                  >
                  <button type="button" onclick={() => void exportHistory('md')}
                    >Markdown (.md)</button
                  >
                  <button type="button" onclick={() => void exportHistory('html')}
                    >HTML (.html)</button
                  >
                </div>
              {/if}
            </div>
          </div>
        </footer>
      {/if}
    </div>
    {#if reader}
      {@const target = reader}
      <div class="history-reader">
        <AttachmentReader
          embedded
          roomId={target.roomId}
          eventId={target.attachment.event_id}
          file={target.attachment.file}
          query={target.attachment.hit ? target.query : undefined}
          start={target.attachment.hit?.start}
          mode={target.attachment.hit ? 'source' : undefined}
          onCompose={closeHistory}
          onJump={(eventId) => {
            closeHistory();
            if (scope) return scope.jump(target.roomId, eventId);
            source.jumpToMessage(eventId);
          }}
          onClose={() => (reader = null)}
        />
      </div>
    {/if}
  </dialog>
{/if}

{#snippet datePresets()}
  <div class="date-presets" role="group" aria-label="快捷日期">
    {#each presets as preset, index (preset.label)}
      <button
        class="action choice"
        type="button"
        aria-pressed={filters.after === preset.after && filters.before === preset.before}
        onclick={() => selectPreset(index)}>{preset.label}</button
      >
    {/each}
  </div>
{/snippet}

{#snippet queryAction()}
  <button
    class="action query-action"
    class:primary={hasDates && result !== 'reading'}
    type="button"
    onclick={result === 'reading' ? stopReading : () => void queryHistory()}
  >
    {#if result === 'reading'}
      <Spinner small />
      停止读取
    {:else}
      {hasDates ? '查询' : '读取全部历史'}
    {/if}
  </button>
{/snippet}

<style>
  /* Native search-header action: never move DOM elements at runtime. */
  .history-launch-container {
    align-items: center;
    display: flex;
    min-width: 0;
  }

  .history-launch {
    align-items: center;
    background: var(--surface-var-container);
    border: var(--border-width) solid var(--surface-container-line);
    border-radius: var(--radius);
    color: var(--surface-on-container);
    cursor: pointer;
    display: inline-flex;
    font: inherit;
    justify-content: center;
    max-width: 100%;
    padding: var(--space-100) var(--space-200);
    white-space: nowrap;
    width: auto;
  }

  .history-dialog {
    background: var(--surface-container);
    border: var(--border-width) solid var(--surface-container-line);
    border-radius: var(--radius);
    box-sizing: border-box;
    color: var(--surface-on-container);
    font: inherit;
    height: min(54rem, calc(100dvh - 2 * var(--space-400)));
    margin: auto;
    max-height: calc(100dvh - 2 * var(--space-400));
    max-width: calc(100vw - 2 * var(--space-400));
    overflow: visible;
    padding: 0;
    width: min(68rem, calc(100vw - 2 * var(--space-400)));
  }

  .history-dialog::backdrop {
    background: color-mix(in srgb, var(--surface-on-container) 42%, transparent);
  }

  .history-reader {
    background: var(--surface-container);
    border-radius: inherit;
    inset: 0;
    overflow: hidden;
    position: absolute;
    z-index: 6;
  }

  .dialog-grid {
    display: grid;
    grid-template-rows: auto auto minmax(0, 1fr) auto;
    height: 100%;
    min-width: 0;
  }

  .dialog-header {
    align-items: center;
    border-bottom: var(--border-width) solid var(--surface-container-line);
    display: flex;
    gap: var(--space-300);
    justify-content: space-between;
    padding: var(--space-300) var(--space-400);
  }

  .dialog-heading {
    align-items: baseline;
    display: flex;
    gap: var(--space-300);
    min-width: 0;
  }

  .dialog-heading h2 {
    flex-shrink: 0;
    font-size: var(--font-size-body);
    font-weight: 700;
    margin: 0;
  }

  .dialog-heading:has(.scope-select) {
    align-items: center;
    display: flex;
  }

  .scope-select {
    background: var(--surface-container);
    border: var(--border-width) solid var(--surface-container-line);
    border-radius: var(--radius);
    color: inherit;
    font: inherit;
    height: 2rem;
    max-width: min(58vw, 26rem);
    min-width: 0;
    padding: var(--space-100) var(--space-200);
    text-overflow: ellipsis;
  }

  @media (pointer: coarse) {
    .scope-select {
      height: var(--control-height-touch);
    }
  }

  .room-name {
    opacity: 0.7;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .close-button {
    background: transparent;
    border: 0;
    color: inherit;
    cursor: pointer;
    font: inherit;
    padding: var(--space-100) var(--space-200);
  }

  .filter-summary {
    align-items: center;
    background: transparent;
    border: 0;
    color: inherit;
    cursor: pointer;
    display: flex;
    font: inherit;
    gap: var(--space-200);
    justify-content: space-between;
    min-height: var(--control-height-touch);
    padding: var(--space-100) var(--space-400);
    text-align: start;
    width: 100%;
  }

  .filter-summary:active {
    background: var(--surface-var-container-active);
  }

  .summary-toggle {
    align-items: center;
    display: inline-flex;
    flex: 0 0 auto;
    gap: var(--space-100);
  }

  .summary-chevron {
    display: inline-flex;
    flex: 0 0 auto;
  }

  .summary-chevron.expanded {
    rotate: 180deg;
  }

  .dialog-filters {
    border-bottom: var(--border-width) solid var(--surface-container-line);
    display: grid;
    gap: var(--space-200);
    padding: var(--space-200) var(--space-400);
    position: relative;
    z-index: 3;
  }

  .dialog-filters.collapsed {
    padding-block: 0;
  }

  .filter-fields {
    display: grid;
    gap: var(--space-200);
  }

  .filter-fields[hidden] {
    display: none;
  }

  .history-feedback.compact-status {
    align-items: center;
    display: flex;
    gap: var(--space-100);
    justify-content: space-between;
    padding-block-end: var(--space-200);
  }

  .date-controls,
  .date-presets,
  .date-filters {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-200);
  }

  .date-presets {
    gap: var(--space-100);
  }

  .date-filters {
    flex: 1 1 36rem;
    min-width: 0;
  }

  .search-filters {
    align-items: end;
    display: grid;
    gap: var(--space-200);
    grid-template-columns: minmax(0, 1.5fr) repeat(3, minmax(0, 1fr));
  }

  .search-filters label {
    display: grid;
    font-size: var(--font-size-small);
    gap: var(--space-100);
    min-width: 0;
  }

  .attachment-search {
    align-items: center;
    display: flex;
    font-size: var(--font-size-small);
    gap: var(--space-100);
    margin-block-start: var(--space-200);
  }

  input[type='search'],
  select {
    background: var(--surface-var-container);
    border: var(--border-width) solid var(--surface-container-line);
    border-radius: var(--radius);
    box-sizing: border-box;
    color: inherit;
    font: inherit;
    min-width: 0;
    padding: var(--space-200);
    width: 100%;
  }

  .history-stat {
    font-size: var(--font-size-small);
    opacity: 0.75;
  }

  .message-area {
    min-height: 0;
    overflow: auto;
    overscroll-behavior: contain;
    padding: var(--space-300) var(--space-400);
  }

  .history-message {
    border-bottom: var(--border-width) solid var(--surface-container-line);
    overflow-wrap: anywhere;
    padding: var(--space-200) 0;
  }

  .message-heading {
    align-items: baseline;
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-200);
    justify-content: space-between;
    margin-bottom: var(--space-100);
  }

  .message-heading strong {
    min-width: 0;
    overflow-wrap: anywhere;
  }

  .message-actions {
    align-items: baseline;
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-200);
  }

  .jump-message {
    background: none;
    border: 0;
    color: var(--primary-main);
    cursor: pointer;
    font: inherit;
    font-size: var(--font-size-small);
    padding: 0;
  }

  .jump-message:hover {
    text-decoration: underline;
  }

  .message-heading time {
    font-size: var(--font-size-small);
    opacity: 0.68;
  }

  .message-content {
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }

  .empty-history {
    opacity: 0.75;
    padding: var(--space-400);
    text-align: center;
  }

  .dialog-footer {
    border-top: var(--border-width) solid var(--surface-container-line);
    display: grid;
    gap: var(--space-200);
    padding: var(--space-200) var(--space-400);
    position: relative;
    z-index: 5;
  }

  .feedback-line {
    font-size: var(--font-size-small);
    opacity: 0.78;
    overflow-wrap: anywhere;
  }

  .dialog-actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-200);
    justify-content: flex-end;
  }

  .action {
    background: var(--surface-var-container);
    border: var(--border-width) solid var(--surface-container-line);
    border-radius: var(--radius);
    color: inherit;
    cursor: pointer;
    font: inherit;
    padding: var(--space-200);
  }

  .action.primary {
    background: var(--primary-container);
    color: var(--primary-on-container);
  }

  .action:disabled {
    cursor: not-allowed;
    opacity: 0.5;
  }

  .compact-stop {
    flex: 0 0 auto;
    font-size: var(--font-size-small);
    padding: var(--space-100) var(--space-200);
  }

  .date-presets .choice[aria-pressed='true'] {
    border-color: var(--primary-main);
  }

  .query-action {
    align-items: center;
    display: inline-flex;
    gap: var(--space-100);
  }

  :is(.date-controls, .compact-date-actions, .message-area) .action:hover {
    background: var(--surface-var-container-hover);
  }

  :is(.date-controls, .compact-date-actions, .message-area) .action:active {
    background: var(--surface-var-container-active);
    transition: none;
  }

  :is(.date-controls, .compact-date-actions) .action:is(.primary, [aria-pressed='true']):hover {
    background: var(--primary-container-hover);
  }

  :is(.date-controls, .compact-date-actions) .action:is(.primary, [aria-pressed='true']):active {
    background: var(--primary-container-active);
  }

  @media (width <= 36rem) {
    .compact-date-actions {
      align-items: stretch;
      display: grid;
      gap: var(--space-200);
      grid-template-columns: minmax(0, 1fr) max-content;
      padding: var(--space-200) var(--space-400);
    }

    .date-presets {
      flex-wrap: nowrap;
    }

    .compact-date-actions .action {
      font-size: var(--font-size-small);
      white-space: nowrap;
    }

    .compact-date-actions .choice[aria-pressed='true'] {
      background: var(--primary-container);
      color: var(--primary-on-container);
    }

    .query-action {
      box-sizing: border-box;
      inline-size: max(6rem, calc(6em + 2 * var(--space-200) + 2 * var(--border-width)));
      justify-content: center;
    }

    .date-filters {
      display: grid;
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }

    .search-filters {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }

    .search-filters > :first-child,
    .search-filters > :last-child {
      grid-column: 1 / -1;
    }

    .dialog-heading {
      display: block;
    }

    .history-dialog {
      height: calc(100dvh - 2 * var(--space-200));
      max-height: calc(100dvh - 2 * var(--space-200));
      max-width: calc(100vw - 2 * var(--space-200));
      width: calc(100vw - 2 * var(--space-200));
    }

    .dialog-filters {
      max-height: 45dvh;
      overflow-y: auto;
      padding-block-start: 0;
    }

    .dialog-actions {
      justify-content: flex-start;
    }
  }

  .earlier-messages {
    display: block;
    margin-inline: auto;
    min-height: 2.75rem;
    padding-inline: var(--space-300);
  }

  .media-preview {
    align-items: center;
    background: var(--surface-var-container);
    border: var(--border-width) solid var(--surface-container-line);
    border-radius: var(--radius);
    color: inherit;
    cursor: pointer;
    display: flex;
    font: inherit;
    gap: var(--space-300);
    min-height: 6rem;
    padding: var(--space-300);
    text-align: start;
    width: min(100%, 30rem);
  }

  .preview-icon {
    background: var(--surface-container);
    border-radius: var(--radius);
    display: grid;
    flex: 0 0 5rem;
    font-size: var(--font-size-body);
    height: 4.8rem;
    place-items: center;
  }

  .preview-description {
    display: grid;
    gap: var(--space-100);
    min-width: 0;
  }

  .preview-description small {
    opacity: 0.7;
  }

  .preview-name {
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }

  .link-cards {
    display: grid;
    gap: var(--space-100);
    margin-top: var(--space-200);
  }

  .link-preview {
    align-items: center;
    background: var(--surface-var-container);
    border: var(--border-width) solid var(--surface-container-line);
    border-radius: var(--radius);
    box-sizing: border-box;
    color: var(--primary-main);
    display: flex;
    gap: var(--space-200);
    min-width: 0;
    padding: var(--space-200);
    text-decoration: none;
    width: min(100%, 34rem);
  }

  .media-preview:hover,
  .link-preview:hover {
    border-color: var(--primary-main);
  }

  .link-preview span:last-child {
    display: grid;
    gap: var(--space-100);
    min-width: 0;
  }

  .link-preview small {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .link-icon {
    font-size: var(--font-size-body);
  }

  .format-menu-wrap {
    position: relative;
  }

  .format-menu {
    background: var(--surface-container);
    border: var(--border-width) solid var(--surface-container-line);
    border-radius: var(--radius);
    bottom: calc(100% + var(--space-100));
    box-shadow: 0 8px 25px color-mix(in srgb, var(--surface-on-container) 16%, transparent);
    display: grid;
    inset-inline-end: 0;
    min-width: 12rem;
    padding: var(--space-100);
    position: absolute;
    z-index: 6;
  }

  .format-menu button {
    background: transparent;
    border: 0;
    border-radius: var(--radius);
    color: inherit;
    cursor: pointer;
    font: inherit;
    padding: var(--space-200);
    text-align: start;
  }

  .format-menu button:hover {
    background: var(--surface-var-container);
  }

  @media (width <= 36rem) {
    .format-menu {
      inset-inline: 0 auto;
    }
  }
</style>
