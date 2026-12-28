import { useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  ChevronDown,
  ChevronRight,
  ImagePlus,
  Loader2,
  Pencil,
  Plus,
  Radio,
  Trash2,
  Wifi,
  WifiOff,
  X,
} from "lucide-react";
import { toast } from "sonner";

import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import { Info } from "lucide-react";
import { cn } from "@/lib/utils";
import { ConfirmDialog } from "@/components/common/confirm-dialog";
import { v2Api, type MonitorEndpoint, type MonitorMode } from "@/lib/v2-api";
import {
  useMonitorEndpointsQuery,
  useAddMonitorEndpointMutation,
  useUpdateMonitorEndpointMutation,
  useRemoveMonitorEndpointMutation,
  useUpdateMonitorCategoryMutation,
} from "@/lib/query/v2-hooks";

interface EndpointFormData {
  agentId: string;
  categoryName: string;
  name: string;
  endpointUrl: string;
  mode: MonitorMode;
  pollIntervalSecs: number;
  authToken: string;
  iconB64: string;
}

const emptyForm: EndpointFormData = {
  agentId: "",
  categoryName: "",
  name: "",
  endpointUrl: "",
  mode: "pull",
  pollIntervalSecs: 5,
  authToken: "",
  iconB64: "",
};

const MAX_ICON_SIZE = 64 * 1024; // 64 KB base64 limit

export function MonitorEndpointsCard() {
  const { t } = useTranslation();
  return (
    <Card>
      <CardHeader className="pb-3">
        <CardTitle className="flex items-center gap-2 text-base">
          <Radio className="h-4 w-4 text-muted-foreground" />
          {t("monitorEndpointTitle")}
          <TooltipProvider delayDuration={200}>
            <Tooltip>
              <TooltipTrigger asChild>
                <Info className="ml-0.5 h-3.5 w-3.5 cursor-help text-muted-foreground/50 hover:text-muted-foreground transition-colors" />
              </TooltipTrigger>
              <TooltipContent
                side="bottom"
                className="max-w-xs text-xs leading-relaxed"
              >
                {t("monitorEndpointDesc")}
              </TooltipContent>
            </Tooltip>
          </TooltipProvider>
        </CardTitle>
      </CardHeader>
      <CardContent className="space-y-4">
        <MonitorEndpointsBody />
      </CardContent>
    </Card>
  );
}

/* ─── Category type for the selector ─── */

interface CategoryItem {
  agentId: string;
  icon: string | null;
  label: string;
}

/* ─── Main body: endpoint list + dialog state ─── */

export function MonitorEndpointsBody() {
  const { t } = useTranslation();
  const { data: endpoints, isLoading } = useMonitorEndpointsQuery();
  const addMutation = useAddMonitorEndpointMutation();
  const updateMutation = useUpdateMonitorEndpointMutation();
  const removeMutation = useRemoveMonitorEndpointMutation();
  const updateCategoryMutation = useUpdateMonitorCategoryMutation();

  // Dialog state — form data lives here so it's ready before first render
  const [pendingRemove, setPendingRemove] = useState<Pick<MonitorEndpoint, "id" | "name"> | null>(null);
  const [dialogOpen, setDialogOpen] = useState(false);
  const [editingEndpoint, setEditingEndpoint] = useState<MonitorEndpoint | null>(null);
  const [formData, setFormData] = useState<EndpointFormData>(emptyForm);
  const [selectedCategory, setSelectedCategory] = useState<string | null>(null);
  const [testResult, setTestResult] = useState<{ ok: boolean; message: string } | null>(null);
  const [testing, setTesting] = useState(false);

  // Category inline-edit state
  const [editingCategory, setEditingCategory] = useState<string | null>(null);
  const [draftCategoryName, setDraftCategoryName] = useState("");
  const categoryIconRef = useRef<HTMLInputElement>(null);
  const [categoryIconTarget, setCategoryIconTarget] = useState<string | null>(null);

  const busy =
    addMutation.isPending || updateMutation.isPending || removeMutation.isPending;

  // Group endpoints by agentId (category)
  const groups = useMemo(() => {
    if (!endpoints) return [];
    const map = new Map<
      string,
      { agentId: string; categoryName: string | null; icon: string | null; endpoints: MonitorEndpoint[] }
    >();
    for (const ep of endpoints) {
      const existing = map.get(ep.agentId);
      if (existing) {
        existing.endpoints.push(ep);
        if (!existing.icon && ep.iconB64) existing.icon = ep.iconB64;
        if (!existing.categoryName && ep.categoryName) existing.categoryName = ep.categoryName;
      } else {
        map.set(ep.agentId, {
          agentId: ep.agentId,
          categoryName: ep.categoryName ?? null,
          icon: ep.iconB64 ?? null,
          endpoints: [ep],
        });
      }
    }
    return Array.from(map.values());
  }, [endpoints]);

  const categories = useMemo<CategoryItem[]>(() => {
    return groups.map((g) => ({
      agentId: g.agentId,
      icon: g.icon,
      label: g.categoryName ?? g.agentId,
    }));
  }, [groups]);

  /* ── Dialog open / close ── */

  function openAddDialog() {
    // Pre-select if only one category
    if (categories.length === 1) {
      setSelectedCategory(categories[0].agentId);
      setFormData({ ...emptyForm, agentId: categories[0].agentId });
    } else {
      setSelectedCategory(null);
      setFormData(emptyForm);
    }
    setTestResult(null);
    setEditingEndpoint(null);
    setDialogOpen(true);
  }

  function openEditDialog(ep: MonitorEndpoint) {
    setFormData({
      agentId: ep.agentId,
      categoryName: ep.categoryName ?? "",
      name: ep.name,
      endpointUrl: ep.endpointUrl,
      mode: ep.mode,
      pollIntervalSecs: ep.pollIntervalSecs,
      authToken: ep.authToken ?? "",
      iconB64: ep.iconB64 ?? "",
    });
    setSelectedCategory(ep.agentId);
    setTestResult(null);
    setEditingEndpoint(ep);
    setDialogOpen(true);
  }

  function closeDialog() {
    setDialogOpen(false);
    setEditingEndpoint(null);
    setFormData(emptyForm);
    setSelectedCategory(null);
    setTestResult(null);
    setTesting(false);
  }

  /* ── Form helpers (used by dialog callbacks) ── */

  function handleIconUpload(e: React.ChangeEvent<HTMLInputElement>) {
    const file = e.target.files?.[0];
    if (!file) return;
    if (file.size > MAX_ICON_SIZE) {
      toast.error(t("monitorEndpointIconTooLarge"));
      return;
    }
    const reader = new FileReader();
    reader.onload = () => {
      setFormData((f) => ({ ...f, iconB64: reader.result as string }));
    };
    reader.readAsDataURL(file);
  }

  function handleSave() {
    const isEdit = editingEndpoint !== null;
    const agentId = isEdit
      ? formData.agentId.trim().toLowerCase()
      : (selectedCategory ?? formData.agentId.trim().toLowerCase());

    if (isEdit) {
      addMutation.reset(); // clear stale state
      updateMutation.mutate(
        {
          id: editingEndpoint!.id,
          agentId,
          name: formData.name.trim(),
          endpointUrl: formData.endpointUrl.trim(),
          mode: formData.mode,
          pollIntervalSecs: formData.pollIntervalSecs,
          authToken: formData.authToken.trim() || undefined,
          iconB64: formData.iconB64 || undefined,
        },
        { onSuccess: closeDialog },
      );
    } else {
      updateMutation.reset();
      addMutation.mutate(
        {
          agentId,
          name: formData.name.trim(),
          endpointUrl: formData.endpointUrl.trim(),
          mode: formData.mode,
          pollIntervalSecs: formData.pollIntervalSecs,
          authToken: formData.authToken.trim() || null,
          iconB64: formData.iconB64 || null,
          categoryName: selectedCategory === null ? formData.categoryName.trim() || null : null,
        },
        { onSuccess: closeDialog },
      );
    }
  }

  async function handleTest() {
    setTesting(true);
    setTestResult(null);
    try {
      const result = await v2Api.testMonitorEndpoint(
        formData.endpointUrl.trim(),
        formData.authToken.trim() || null,
      );
      if (result.ok) {
        setTestResult({
          ok: true,
          message: t("monitorEndpointTestOk", {
            health: result.health ?? "ok",
            phase: result.phase ?? "active",
          }),
        });
      } else {
        setTestResult({
          ok: false,
          message: t("monitorEndpointTestFail", {
            error: result.error ?? "Unknown error",
          }),
        });
      }
    } catch (err) {
      setTestResult({
        ok: false,
        message: t("monitorEndpointTestFail", { error: String(err) }),
      });
    } finally {
      setTesting(false);
    }
  }

  function selectCategory(agentId: string) {
    setSelectedCategory(agentId);
    setFormData((f) => ({ ...f, agentId }));
  }

  function selectNewCategory() {
    setSelectedCategory(null);
    setFormData((f) => ({ ...f, agentId: "" }));
  }

  /* ── Category inline edit ── */

  function startEditCategory(agentId: string, currentName: string) {
    setEditingCategory(agentId);
    setDraftCategoryName(currentName);
  }

  function saveCategoryName() {
    if (!editingCategory) return;
    const trimmed = draftCategoryName.trim();
    if (trimmed) {
      updateCategoryMutation.mutate({ agentId: editingCategory, categoryName: trimmed });
    }
    setEditingCategory(null);
    setDraftCategoryName("");
  }

  function handleCategoryIconUpload(e: React.ChangeEvent<HTMLInputElement>) {
    const file = e.target.files?.[0];
    if (!file || !categoryIconTarget) return;
    if (file.size > MAX_ICON_SIZE) {
      toast.error(t("monitorEndpointIconTooLarge"));
      return;
    }
    const reader = new FileReader();
    reader.onload = () => {
      updateCategoryMutation.mutate({
        agentId: categoryIconTarget,
        iconB64: reader.result as string,
      });
    };
    reader.readAsDataURL(file);
    setCategoryIconTarget(null);
  }

  const modeLabels: Record<MonitorMode, string> = {
    pull: t("monitorEndpointModePull"),
    push: t("monitorEndpointModePush"),
    hybrid: t("monitorEndpointModeHybrid"),
  };

  return (
    <div className="space-y-4">
      {/* Shared hidden file input for category icon upload */}
      <input
        ref={categoryIconRef}
        type="file"
        accept="image/png,image/svg+xml,image/jpeg"
        className="hidden"
        onChange={handleCategoryIconUpload}
      />

      {/* Grouped endpoints list */}
      {isLoading ? (
        <div className="flex items-center justify-center py-4">
          <Loader2 className="h-5 w-5 animate-spin text-muted-foreground" />
        </div>
      ) : groups.length > 0 ? (
        <div className="space-y-3">
          {groups.map((group) => (
            <div key={group.agentId} className="space-y-1.5">
              {/* Category header */}
              <div className="flex items-center gap-2">
                <AgentAvatar
                  icon={group.icon}
                  name={group.categoryName ?? group.agentId}
                  size={20}
                />
                {editingCategory === group.agentId ? (
                  <Input
                    value={draftCategoryName}
                    onChange={(e) => setDraftCategoryName(e.target.value)}
                    onBlur={saveCategoryName}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") saveCategoryName();
                      if (e.key === "Escape") {
                        setEditingCategory(null);
                        setDraftCategoryName("");
                      }
                    }}
                    className="h-6 w-32 text-xs"
                    autoFocus
                  />
                ) : (
                  <span
                    className="cursor-text text-xs font-semibold text-muted-foreground uppercase tracking-wide"
                    onDoubleClick={() =>
                      startEditCategory(
                        group.agentId,
                        group.categoryName ?? group.agentId,
                      )
                    }
                    title={t("monitorEndpointEditCategoryHint")}
                  >
                    {group.categoryName ?? group.agentId}
                  </span>
                )}
                <span className="text-[10px] text-muted-foreground/60">
                  {group.endpoints.length}
                </span>
                <button
                  type="button"
                  className="ml-auto flex h-5 w-5 items-center justify-center rounded transition-colors hover:bg-muted/50"
                  onClick={() => {
                    setCategoryIconTarget(group.agentId);
                    setTimeout(() => categoryIconRef.current?.click(), 0);
                  }}
                  title={t("monitorEndpointUploadIcon")}
                >
                  <ImagePlus className="h-3 w-3 text-muted-foreground/50" />
                </button>
              </div>
              {/* Endpoints in this category */}
              {group.endpoints.map((ep) => (
                <div
                  key={ep.id}
                  className={cn(
                    "flex items-center justify-between gap-3 rounded-md border border-border/60 px-3 py-2 ml-1 transition-opacity",
                    !ep.enabled && "opacity-50",
                  )}
                >
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center gap-2">
                      <p className="truncate text-sm font-medium">{ep.name}</p>
                      {!ep.enabled && (
                        <span className="shrink-0 rounded bg-muted px-1.5 py-0.5 text-[10px] font-medium text-muted-foreground">
                          {t("monitorEndpointDisabled")}
                        </span>
                      )}
                    </div>
                    <p className="truncate text-xs text-muted-foreground">
                      {modeLabels[ep.mode]} · {ep.endpointUrl}
                    </p>
                  </div>
                  <div className="flex items-center gap-1">
                    <Switch
                      checked={ep.enabled}
                      onCheckedChange={(enabled) =>
                        updateMutation.mutate({ id: ep.id, enabled })
                      }
                      disabled={busy}
                      aria-label={t("monitorEndpointEnabled")}
                    />
                    <Button
                      variant="ghost"
                      size="icon"
                      className="h-7 w-7"
                      onClick={() => openEditDialog(ep)}
                      disabled={busy}
                      aria-label={t("monitorEndpointEdit")}
                    >
                      <Pencil className="h-3.5 w-3.5" />
                    </Button>
                    <Button
                      variant="ghost"
                      size="icon"
                      className="h-7 w-7 text-destructive hover:text-destructive"
                      onClick={() => setPendingRemove({ id: ep.id, name: ep.name })}
                      disabled={busy}
                      aria-label={t("monitorEndpointDelete")}
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </Button>
                  </div>
                </div>
              ))}
            </div>
          ))}
        </div>
      ) : (
        <p className="text-sm text-muted-foreground">
          {t("monitorEndpointEmpty")}
        </p>
      )}

      {/* Add button */}
      <Button
        variant="outline"
        size="sm"
        className="gap-2"
        onClick={openAddDialog}
      >
        <Plus className="h-4 w-4" />
        {t("monitorEndpointAdd")}
      </Button>

      {/* Protocol guide */}
      <ProtocolGuide />

      <ConfirmDialog
        open={!!pendingRemove}
        title={t("monitorEndpointConfirmDelete", { name: pendingRemove?.name ?? "" })}
        description={t("cannotUndo")}
        tone="danger"
        confirmLabel={t("delete")}
        cancelLabel={t("cancel")}
        busy={removeMutation.isPending}
        onCancel={() => setPendingRemove(null)}
        onConfirm={() => {
          if (pendingRemove) removeMutation.mutate(pendingRemove.id, { onSuccess: () => setPendingRemove(null) });
        }}
      />

      {/* Edit / Add Dialog */}
      <EndpointEditDialog
        open={dialogOpen}
        onOpenChange={(open) => (open ? setDialogOpen(true) : closeDialog())}
        isEdit={editingEndpoint !== null}
        formData={formData}
        setFormData={setFormData}
        selectedCategory={selectedCategory}
        categories={categories}
        testResult={testResult}
        testing={testing}
        onSave={handleSave}
        onTest={handleTest}
        onIconUpload={handleIconUpload}
        onSelectCategory={selectCategory}
        onSelectNewCategory={selectNewCategory}
        saving={addMutation.isPending || updateMutation.isPending}
      />
    </div>
  );
}

/* ─── Endpoint Edit Dialog (controlled, stateless) ─── */

function EndpointEditDialog({
  open,
  onOpenChange,
  isEdit,
  formData,
  setFormData,
  selectedCategory,
  categories,
  testResult,
  testing,
  onSave,
  onTest,
  onIconUpload,
  onSelectCategory,
  onSelectNewCategory,
  saving,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  isEdit: boolean;
  formData: EndpointFormData;
  setFormData: React.Dispatch<React.SetStateAction<EndpointFormData>>;
  selectedCategory: string | null;
  categories: CategoryItem[];
  testResult: { ok: boolean; message: string } | null;
  testing: boolean;
  onSave: () => void;
  onTest: () => void;
  onIconUpload: (e: React.ChangeEvent<HTMLInputElement>) => void;
  onSelectCategory: (agentId: string) => void;
  onSelectNewCategory: () => void;
  saving: boolean;
}) {
  const { t } = useTranslation();

  const modeLabels: Record<MonitorMode, string> = {
    pull: t("monitorEndpointModePull"),
    push: t("monitorEndpointModePush"),
    hybrid: t("monitorEndpointModeHybrid"),
  };

  const canSave =
    (isEdit || selectedCategory || formData.agentId.trim()) &&
    formData.name.trim() &&
    formData.endpointUrl.trim();

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-w-[520px] grid-rows-[auto_minmax(0,1fr)_auto] overflow-hidden" aria-describedby={undefined}>
        <DialogHeader>
          <DialogTitle>
            {isEdit
              ? t("monitorEndpointDialogTitleEdit")
              : t("monitorEndpointDialogTitleAdd")}
          </DialogTitle>
        </DialogHeader>

        <div className="-mx-1 space-y-3 overflow-y-auto p-1">
          {/* Category selector (only when adding) */}
          {!isEdit && categories.length > 0 && (
            <div className="space-y-1.5">
              <label className="text-xs font-medium text-muted-foreground">
                {t("monitorEndpointCategory")}
              </label>
              <div className="flex flex-wrap gap-1.5">
                {categories.map((cat) => (
                  <button
                    key={cat.agentId}
                    type="button"
                    className={cn(
                      "flex items-center gap-1.5 rounded-md border px-2.5 py-1.5 text-xs transition-colors",
                      selectedCategory === cat.agentId
                        ? "border-primary bg-primary/10 text-primary"
                        : "border-border/60 text-muted-foreground hover:border-border hover:bg-muted/50",
                    )}
                    onClick={() => onSelectCategory(cat.agentId)}
                  >
                    <AgentAvatar icon={cat.icon} name={cat.label} size={14} />
                    {cat.label}
                  </button>
                ))}
                <button
                  type="button"
                  className={cn(
                    "flex items-center gap-1.5 rounded-md border px-2.5 py-1.5 text-xs transition-colors",
                    selectedCategory === null
                      ? "border-primary bg-primary/10 text-primary"
                      : "border-border/60 text-muted-foreground hover:border-border hover:bg-muted/50",
                  )}
                  onClick={onSelectNewCategory}
                >
                  <Plus className="h-3 w-3" />
                  {t("monitorEndpointNewCategory")}
                </button>
              </div>
            </div>
          )}

          {/* New category fields */}
          {!isEdit && selectedCategory === null && (
            <div className="grid grid-cols-[minmax(0,1fr)_auto] gap-3 sm:grid-cols-[1fr_1fr_auto]">
              <div className="col-span-full space-y-1 sm:col-span-1">
                <label className="text-xs font-medium text-muted-foreground">
                  {t("monitorEndpointAgentId")}
                </label>
                <Input
                  value={formData.agentId}
                  onChange={(e) =>
                    setFormData({ ...formData, agentId: e.target.value })
                  }
                  placeholder={t("monitorEndpointAgentIdPlaceholder")}
                  className="h-8 text-sm"
                  disabled={saving}
                />
              </div>
              <div className="space-y-1">
                <label className="text-xs font-medium text-muted-foreground">
                  {t("monitorEndpointCategoryName")}
                </label>
                <Input
                  value={formData.categoryName}
                  onChange={(e) =>
                    setFormData({ ...formData, categoryName: e.target.value })
                  }
                  placeholder={t("monitorEndpointCategoryNamePlaceholder")}
                  className="h-8 text-sm"
                  disabled={saving}
                />
              </div>
              <div className="space-y-1">
                <label className="text-xs font-medium text-muted-foreground">
                  {t("monitorEndpointIcon")}
                </label>
                <IconUploadButton
                  iconB64={formData.iconB64}
                  onUpload={onIconUpload}
                  onClear={() => setFormData((f) => ({ ...f, iconB64: "" }))}
                  name={formData.categoryName || formData.agentId}
                  disabled={saving}
                />
              </div>
            </div>
          )}

          {/* Endpoint name */}
          <div className="space-y-1">
            <label className="text-xs font-medium text-muted-foreground">
              {t("monitorEndpointName")}
            </label>
            <Input
              value={formData.name}
              onChange={(e) =>
                setFormData({ ...formData, name: e.target.value })
              }
              placeholder={t("monitorEndpointNamePlaceholder")}
              className="h-8 text-sm"
              disabled={saving}
            />
          </div>

          {/* Endpoint URL */}
          <div className="space-y-1">
            <label className="text-xs font-medium text-muted-foreground">
              {t("monitorEndpointUrl")}
            </label>
            <Input
              value={formData.endpointUrl}
              onChange={(e) =>
                setFormData({ ...formData, endpointUrl: e.target.value })
              }
              placeholder={t("monitorEndpointUrlPlaceholder")}
              className="h-8 text-sm"
              disabled={saving}
            />
          </div>

          {/* Mode + Interval */}
          <div className="grid gap-3 sm:grid-cols-[1.25fr_1fr]">
            <div className="space-y-1">
              <label className="text-xs font-medium text-muted-foreground">
                {t("monitorEndpointMode")}
              </label>
              <div className="flex gap-1">
                {(["pull", "push", "hybrid"] as MonitorMode[]).map((mode) => (
                  <Button
                    key={mode}
                    variant={formData.mode === mode ? "default" : "outline"}
                    size="sm"
                    className="h-8 flex-1 text-xs"
                    onClick={() => setFormData({ ...formData, mode })}
                    disabled={saving}
                  >
                    {modeLabels[mode]}
                  </Button>
                ))}
              </div>
            </div>
            <div className="space-y-1">
              <label className="text-xs font-medium text-muted-foreground">
                {t("monitorEndpointInterval")}
              </label>
              <Input
                type="number"
                min={1}
                max={300}
                value={formData.pollIntervalSecs}
                onChange={(e) =>
                  setFormData({
                    ...formData,
                    pollIntervalSecs: Math.max(1, Number(e.target.value)),
                  })
                }
                className="h-8 text-sm"
                disabled={saving}
              />
            </div>
          </div>

          {/* Auth token */}
          <div className="space-y-1">
            <label className="text-xs font-medium text-muted-foreground">
              {t("monitorEndpointAuth")}
            </label>
            <Input
              type="password"
              value={formData.authToken}
              onChange={(e) =>
                setFormData({ ...formData, authToken: e.target.value })
              }
              placeholder={t("monitorEndpointAuthPlaceholder")}
              className="h-8 text-sm"
              disabled={saving}
            />
          </div>

          {/* Test result */}
          {testResult && (
            <div
              className={cn(
                "flex items-center gap-2 rounded-md px-3 py-2 text-xs",
                testResult.ok
                  ? "bg-emerald-500/10 text-emerald-600 dark:text-emerald-400"
                  : "bg-red-500/10 text-red-600 dark:text-red-400",
              )}
            >
              {testResult.ok ? (
                <Wifi className="h-3.5 w-3.5 shrink-0" />
              ) : (
                <WifiOff className="h-3.5 w-3.5 shrink-0" />
              )}
              <span className="[overflow-wrap:anywhere]">{testResult.message}</span>
            </div>
          )}
        </div>

        <DialogFooter className="sm:justify-between">
          <Button
            variant="outline"
            size="sm"
            onClick={onTest}
            disabled={testing || !formData.endpointUrl.trim()}
          >
            {testing ? t("monitorEndpointTesting") : t("monitorEndpointTest")}
          </Button>
          <div className="flex gap-2">
            <Button
              variant="ghost"
              size="sm"
              onClick={() => onOpenChange(false)}
              disabled={saving}
            >
              {t("monitorEndpointCancel")}
            </Button>
            <Button
              size="sm"
              onClick={onSave}
              disabled={saving || !canSave}
            >
              {t("monitorEndpointSave")}
            </Button>
          </div>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/* ─── Protocol Guide (collapsible) ─── */

function ProtocolGuide() {
  const { t } = useTranslation();
  const [showGuide, setShowGuide] = useState(false);

  return (
    <div className="border-t border-border/60 pt-3">
      <button
        type="button"
        className="flex items-center gap-1.5 text-xs font-medium text-muted-foreground hover:text-foreground transition-colors"
        onClick={() => setShowGuide(!showGuide)}
      >
        {showGuide ? (
          <ChevronDown className="h-3.5 w-3.5" />
        ) : (
          <ChevronRight className="h-3.5 w-3.5" />
        )}
        {t("monitorEndpointProtocolHelp")}
      </button>
      {showGuide && (
        <div className="mt-2 rounded-md bg-muted/30 p-3 text-xs leading-relaxed text-muted-foreground">
          <p>{t("monitorEndpointProtocolGuide")}</p>
          <pre className="mt-2 overflow-x-auto rounded bg-muted/50 p-2 font-mono text-[10px] leading-tight">
{`{
  "protocolVersion": "1.0",
  "agentId": "my-agent",
  "health": "blue",
  "phase": "running",
  "projects": [
    {
      "projectId": "my-project",
      "name": "My Project",
      "health": "blue",
      "phase": "running",
      "sessionCount": 1,
      "lastActivityAt": "2026-07-27T10:00:00Z"
    }
  ],
  "checkedAt": "2026-07-27T10:00:05Z"
}`}
          </pre>
        </div>
      )}
    </div>
  );
}

/* ─── Agent Avatar ─── */

function AgentAvatar({
  icon,
  name,
  size = 20,
}: {
  icon: string | null | undefined;
  name: string;
  size?: number;
}) {
  const initial = name.charAt(0).toUpperCase();
  const fontSize = Math.round(size * 0.5);

  if (icon) {
    return (
      <img
        src={icon}
        alt={name}
        className="shrink-0 rounded-sm object-contain"
        style={{ width: size, height: size }}
      />
    );
  }

  return (
    <div
      className="flex shrink-0 items-center justify-center rounded-sm bg-muted font-semibold text-muted-foreground"
      style={{ width: size, height: size, fontSize }}
    >
      {initial}
    </div>
  );
}

/* ─── Icon Upload Button ─── */

function IconUploadButton({
  iconB64,
  onUpload,
  onClear,
  name,
  disabled,
}: {
  iconB64: string;
  onUpload: (e: React.ChangeEvent<HTMLInputElement>) => void;
  onClear: () => void;
  name: string;
  disabled: boolean;
}) {
  const inputRef = useRef<HTMLInputElement>(null);

  return (
    <div className="relative">
      <input
        ref={inputRef}
        type="file"
        accept="image/png,image/svg+xml,image/jpeg"
        className="hidden"
        onChange={onUpload}
        disabled={disabled}
      />
      <button
        type="button"
        className="flex h-8 w-8 items-center justify-center rounded-md border border-border/60 transition-colors hover:bg-muted/50"
        onClick={() => inputRef.current?.click()}
        disabled={disabled}
        title={name || "Upload icon"}
      >
        {iconB64 ? (
          <img
            src={iconB64}
            alt=""
            className="h-5 w-5 rounded-sm object-contain"
          />
        ) : (
          <ImagePlus className="h-3.5 w-3.5 text-muted-foreground" />
        )}
      </button>
      {iconB64 && (
        <button
          type="button"
          className="absolute -right-1 -top-1 flex h-3.5 w-3.5 items-center justify-center rounded-full bg-destructive text-destructive-foreground"
          onClick={(e) => {
            e.stopPropagation();
            onClear();
          }}
        >
          <X className="h-2 w-2" />
        </button>
      )}
    </div>
  );
}
