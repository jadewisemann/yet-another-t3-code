package server

import (
	"context"
	_ "embed"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"os"
	"strings"
	"sync"

	"github.com/jadewisemann/yet-another-t3-code/server/internal/codex"
	"github.com/jadewisemann/yet-another-t3-code/server/internal/store"
)

// Runs: a message sent to a thread starts a run, which drives one provider
// turn (spec/behavior/runs.md). Every step is recorded as the v2 events
// upstream emits, in upstream's order, so the thread projection and the
// thread stream match (scenario message-dispatch).

//go:embed codex-capabilities.json
var codexCapabilities json.RawMessage

// encodeURIComponent escapes s as JavaScript's encodeURIComponent does.
func encodeURIComponent(s string) string {
	const keep = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_.!~*'()"
	var b strings.Builder
	for i := 0; i < len(s); i++ {
		c := s[i]
		if strings.IndexByte(keep, c) >= 0 {
			b.WriteByte(c)
		} else {
			fmt.Fprintf(&b, "%%%02X", c)
		}
	}
	return b.String()
}

// runIDs are the ids of one run's entities, in upstream's formats.
type runIDs struct {
	thread, run, attempt, root, providerThread, session, scope string
	ordinal                                                    int
}

// driverOf is the driver of a provider instance: the built-in instances
// are named after their drivers.
func driverOf(instance string) string {
	if instance == claudeDriver {
		return claudeDriver
	}
	return "codex"
}

func newRunIDs(threadID, instanceID, driver string, ordinal int, providerThread, session string) runIDs {
	run := fmt.Sprintf("run:thread:%s:ordinal:%d", threadID, ordinal)
	if providerThread == "" {
		providerThread = "provider-thread:provider:" + driver + ":native-thread:" + encodeURIComponent("pending:"+run)
	}
	if session == "" {
		session = "provider-session:provider-instance:" + instanceID + ":shared"
	}
	return runIDs{
		thread:         threadID,
		run:            run,
		attempt:        "run-attempt:run:" + encodeURIComponent(run) + ":attempt:1",
		root:           "node:run:" + encodeURIComponent(run) + ":root",
		providerThread: providerThread,
		session:        session,
		scope:          "checkpoint-scope:thread:" + threadID + ":name:root",
		ordinal:        ordinal,
	}
}

func (ids runIDs) checkpoint(n int) string {
	return fmt.Sprintf("checkpoint:scope:%s:name:%d", encodeURIComponent(ids.scope), n)
}

// envelope builds a v2 event. cause is the middle part of the event id:
// "command:<id>", "provider-session:<enc id>", or "" for the orchestrator.
func envelope(threadID, cause, typ string, payload any) (store.Draft, error) {
	raw, err := json.Marshal(payload)
	if err != nil {
		return store.Draft{}, err
	}
	u, err := newUUID()
	if err != nil {
		return store.Draft{}, err
	}
	id := "event:thread:" + threadID + ":"
	if cause != "" {
		id += cause + ":"
	}
	return store.Draft{Type: typ, Data: &store.Envelope{
		ID: id + u, ThreadID: threadID, OccurredAt: store.Now(), Type: typ, Payload: raw,
	}}, nil
}

// event is a draft under construction.
type event struct {
	cause, typ, runID, nodeID, driver string
	payload                           any
}

func (r *runState) drafts(events ...event) ([]store.Draft, error) {
	out := make([]store.Draft, 0, len(events))
	for _, e := range events {
		d, err := envelope(r.ids.thread, e.cause, e.typ, e.payload)
		if err != nil {
			return nil, err
		}
		env := d.Data.(*store.Envelope)
		env.RunID, env.NodeID, env.Driver, env.ProviderInstanceID = e.runID, e.nodeID, e.driver, r.instance
		out = append(out, d)
	}
	return out, nil
}

func (r *runState) append(ctx context.Context, events ...event) error {
	drafts, err := r.drafts(events...)
	if err != nil {
		return err
	}
	_, err = r.srv.store.DecideMany(ctx, "", func(*store.State) ([]store.Draft, error) { return drafts, nil })
	return err
}

// runState is what the run goroutine knows about its run.
type runState struct {
	srv           *Server
	ids           runIDs
	driver        string // "codex" or "claudeAgent"
	instance      string
	model         string
	modelSel      json.RawMessage
	cwd           string
	title         string
	text          string
	userMessageID string
	requestedAt   string
	startedAt     string
	nativeThread  string
	turnID        string
	providerTurn  string
	turnStarted   string
	itemOrdinal   int
	session       *store.Entity // the shared provider session, when it exists
	queuePosition int           // the run's place in the queue, while it waits
	ptCreatedAt   string
	ptFirstRun    int
	baseline      *checkpointInfo // the scope's first checkpoint, when this run makes it
	parent        string          // the checkpoint the run's checkpoint follows
	nextCkpt      int
	stop          chan struct{}
	stopOnce      sync.Once
	mu            sync.Mutex // guards itemOrdinal and providerTurn, which stop requests read
	stopRequest   string     // the interrupt-request turn item, once stopped
	answers       chan requestAnswer
	nativeMeta    map[string]any  // the provider thread's nativeMetadata (Claude)
	contextUsage  map[string]any  // the provider thread's contextUsage (Claude)
	turnRef       map[string]any  // the provider turn's nativeTurnRef (Claude)
	tokenUsage    map[string]any  // the provider turn's latest tokenUsage (Claude)
	turnModel     string          // the model the provider turn reported (Claude)
	turnUsage     map[string]any  // the finished turn's turnTokenUsage (Claude)
	workspacePrep json.RawMessage // the launch's workspace strategy, for a deferred run
	attachments   []messageAttachment
	preparing     bool               // the run waits for its workspace and has no checkpoint scope yet
	prepOrdinal   int                // the workspace preparation item's ordinal
	wtStart       *worktreeTurnStart // the session worktrees before the turn
	failure       string             // why the provider failed the turn, when it said
}

type checkpointInfo struct {
	ordinal int
	ref     string
	status  string
	at      string
}

func (r *runState) runPayload(status string, completedAt any, checkpointID any) map[string]any {
	started := any(nil)
	if r.startedAt != "" {
		started = r.startedAt
	}
	m := map[string]any{
		"id": r.ids.run, "threadId": r.ids.thread, "ordinal": r.ids.ordinal,
		"providerInstanceId": r.instance, "modelSelection": r.modelSel,
		"providerThreadId": r.ids.providerThread, "userMessageId": r.userMessageID,
		"rootNodeId": r.ids.root, "activeAttemptId": r.ids.attempt, "status": status,
		"queuePosition": nilIfZero(r.queuePosition), "requestedAt": r.requestedAt, "startedAt": started,
		"completedAt": completedAt, "checkpointId": checkpointID, "contextHandoffId": nil,
	}
	if r.workspacePrep != nil {
		m["workspacePreparation"] = r.workspacePrep
	}
	return m
}

func (r *runState) attemptPayload(status string, completedAt any) map[string]any {
	m := map[string]any{
		"id": r.ids.attempt, "runId": r.ids.run, "attemptOrdinal": 1, "rootNodeId": r.ids.root,
		"providerInstanceId": r.instance, "providerThreadId": r.ids.providerThread,
		"providerTurnId": nil, "reason": "initial", "status": status,
		"startedAt": nilIfEmpty(r.startedAt), "completedAt": completedAt,
	}
	if r.nativeThread != "" {
		m["nativeThreadId"] = r.nativeThread
	}
	return m
}

func (r *runState) rootNode(status string, completedAt any) map[string]any {
	scope := any(r.ids.scope)
	if r.preparing {
		scope = nil
	}
	return map[string]any{
		"id": r.ids.root, "threadId": r.ids.thread, "runId": r.ids.run, "parentNodeId": nil,
		"rootNodeId": r.ids.root, "kind": "root_turn", "status": status, "countsForRun": true,
		"providerThreadId": r.ids.providerThread, "providerTurnId": nil, "nativeItemRef": nil,
		"runtimeRequestId": nil, "checkpointScopeId": scope,
		"startedAt": nilIfEmpty(r.startedAt), "completedAt": completedAt,
	}
}

func (r *runState) providerThread(status string) map[string]any {
	var native any
	if r.nativeThread != "" {
		native = map[string]any{"driver": r.driver, "nativeId": r.nativeThread, "strength": "strong"}
	}
	var meta any
	if r.nativeMeta != nil {
		meta = r.nativeMeta
	}
	return map[string]any{
		"id": r.ids.providerThread, "driver": r.driver, "providerInstanceId": r.instance,
		"providerSessionId": r.ids.session, "appThreadId": r.ids.thread, "ownerNodeId": nil,
		"nativeThreadRef": native, "nativeConversationHeadRef": nil, "status": status,
		"firstRunOrdinal": r.ptFirstRun, "lastRunOrdinal": r.ids.ordinal, "handoffIds": []any{},
		"forkedFrom": nil, "pendingBackgroundTasks": []any{}, "contextUsage": r.contextUsageValue(),
		"nativeMetadata": meta, "goal": nil, "createdAt": r.ptCreatedAt, "updatedAt": store.Now(),
	}
}

func (r *runState) contextUsageValue() any {
	if r.contextUsage == nil {
		return nil
	}
	return r.contextUsage
}

func (r *runState) providerTurnPayload(status string, completedAt any) map[string]any {
	ref := r.turnRef
	if ref == nil {
		ref = map[string]any{"driver": r.driver, "nativeId": r.turnID, "strength": "strong"}
	}
	m := map[string]any{
		"id": r.providerTurn, "providerThreadId": r.ids.providerThread, "nodeId": r.ids.root,
		"runAttemptId": r.ids.attempt, "nativeTurnRef": ref,
		"ordinal": r.ids.ordinal, "status": status, "startedAt": r.turnStarted, "completedAt": completedAt,
	}
	if completedAt != nil {
		if r.turnUsage != nil {
			m["turnTokenUsage"] = r.turnUsage
		} else {
			m["turnTokenUsage"] = map[string]any{"usageScope": "main_agent", "hasSubagents": false, "usageStatus": "unavailable"}
		}
	}
	if r.tokenUsage != nil {
		m["tokenUsage"] = r.tokenUsage
	}
	if r.turnModel != "" {
		m["model"] = r.turnModel
	}
	return m
}

func (r *runState) nextItemOrdinal() int {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.itemOrdinal++
	return r.ids.ordinal*1000000 + r.itemOrdinal
}

func (r *runState) currentTurn() string {
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.providerTurn
}

func nilIfZero(n int) any {
	if n == 0 {
		return nil
	}
	return n
}

func nilIfEmpty(s string) any {
	if s == "" {
		return nil
	}
	return s
}

// --- message.dispatch ---------------------------------------------------------

type messageCommand struct {
	CommandID      string          `json:"commandId"`
	ThreadID       string          `json:"threadId"`
	MessageID      string          `json:"messageId"`
	Text           string          `json:"text"`
	Attachments    json.RawMessage `json:"attachments"`
	CreatedBy      string          `json:"createdBy"`
	CreationSource string          `json:"creationSource"`
	DispatchMode   *struct {
		Type string `json:"type"`
		// WorkspaceStrategy comes with defer_start, which launchThread
		// uses: the run waits in "preparing" until its workspace is ready.
		WorkspaceStrategy json.RawMessage `json:"workspaceStrategy"`
	} `json:"dispatchMode"`
	// ReleaseCommandID names the command that releases a deferred run.
	ReleaseCommandID string `json:"releaseCommandId"`
	// TitleSeed asks for a generated title (launchThread generateTitle).
	TitleSeed *string `json:"titleSeed"`
	// TitleRequestID names the title request; it defaults to the command
	// id. launchThread names it after its own command.
	TitleRequestID string `json:"titleRequestId"`
	// ModelSelection runs this turn, and the ones after it, with another
	// model of the thread's provider (yatt extension EXT-9).
	ModelSelection json.RawMessage `json:"modelSelection"`
}

func latestRun(t *store.Thread) *store.Entity {
	runs := t.Proj.List("runs")
	if len(runs) == 0 {
		return nil
	}
	return runs[len(runs)-1]
}

var activeRunStatuses = map[string]bool{"preparing": true, "queued": true, "starting": true, "running": true, "waiting": true}

// turnModel is the model selection a message runs with: the thread's own, or
// the one the message names when it keeps the thread's provider instance.
// changed reports that the thread's selection moves to it.
func turnModel(t *store.Thread, requested json.RawMessage) (sel json.RawMessage, changed bool, err error) {
	if len(requested) == 0 || string(requested) == "null" {
		return t.ModelSelection, false, nil
	}
	var probe store.Thread
	probe.ModelSelection = requested
	want, _ := providerInstanceID(&probe).(string)
	have, _ := providerInstanceID(t).(string)
	if want != have {
		return nil, false, fmt.Errorf("a thread keeps its provider: %q cannot run a %q model", have, want)
	}
	var a, b any
	_ = json.Unmarshal(requested, &a)
	_ = json.Unmarshal(t.ModelSelection, &b)
	same, _ := json.Marshal(a)
	cur, _ := json.Marshal(b)
	return requested, string(same) != string(cur), nil
}

// newRunState prepares a run of thread t from the projection as it stands:
// the run reuses the thread's codex provider thread, when it has one, and
// its checkpoint follows the scope's latest checkpoint.
func (s *Server) newRunState(st *store.State, t *store.Thread, ordinal int, messageID, text, requestedAt string, modelSel json.RawMessage) (*runState, *store.Entity) {
	instance, _ := providerInstanceID(t).(string)
	driver := driverOf(instance)
	var sel struct {
		Model string `json:"model"`
	}
	_ = json.Unmarshal(modelSel, &sel)
	cwd := ""
	if p := st.Projects[t.ProjectID]; p != nil {
		cwd = p.WorkspaceRoot
	}
	if t.WorktreePath != nil {
		cwd = *t.WorktreePath
	}
	existingPT := ""
	var pt *store.Entity
	for _, e := range t.Proj.List("providerThreads") {
		if e.String("appThreadId") == t.ID && e.String("driver") == driver {
			pt, existingPT = e, e.ID
		}
	}
	session := ""
	if driver == claudeDriver {
		// A Claude session belongs to one thread (upstream ClaudeAdapterV2).
		if pt != nil {
			session = pt.String("providerSessionId")
		} else if u, err := newUUID(); err == nil {
			session = "provider-session:provider-instance:" + instance + ":thread:" + t.ID + ":" + u
		}
	}
	r := &runState{
		srv: s, ids: newRunIDs(t.ID, instance, driver, ordinal, existingPT, session), driver: driver, instance: instance,
		model: sel.Model, modelSel: modelSel, cwd: cwd, title: t.Title, text: text,
		userMessageID: messageID, requestedAt: requestedAt, ptCreatedAt: requestedAt, ptFirstRun: ordinal,
		stop: make(chan struct{}),
	}
	r.session = t.Proj.Get("providerSessions", r.ids.session)
	if pt != nil {
		r.ptCreatedAt = pt.String("createdAt")
		r.ptFirstRun = int(pt.Number("firstRunOrdinal"))
		if ref, ok := pt.Field("nativeThreadRef").(map[string]any); ok {
			r.nativeThread, _ = ref["nativeId"].(string)
		}
		if meta, ok := pt.Field("nativeMetadata").(map[string]any); ok {
			r.nativeMeta = meta
		}
		// The context in use is what the thread's last Claude turn reported.
		for _, turn := range t.Proj.List("providerTurns") {
			if turn.String("providerThreadId") != pt.ID {
				continue
			}
			if u, ok := turn.Field("tokenUsage").(map[string]any); ok {
				r.contextUsage = map[string]any{"usedTokens": u["usedTokens"], "maxTokens": u["maxTokens"]}
			}
		}
	}
	ckpts := 0
	for _, c := range t.Proj.List("checkpoints") {
		if c.String("scopeId") == r.ids.scope {
			ckpts++
			r.parent = c.ID
		}
	}
	r.nextCkpt = ckpts
	return r, pt
}

// userTurnItem is the turn item of the user message that starts run r.
func (r *runState) userTurnItem(createdBy, source, intent string, attachments json.RawMessage, at string) map[string]any {
	return map[string]any{
		"id": "turn-item:message:" + encodeURIComponent(r.userMessageID), "threadId": r.ids.thread, "runId": r.ids.run, "nodeId": r.ids.root,
		"providerThreadId": r.ids.providerThread, "providerTurnId": nil, "nativeItemRef": nil,
		"parentItemId": nil, "ordinal": r.nextItemOrdinal(), "status": "completed", "title": nil,
		"startedAt": at, "completedAt": at, "updatedAt": at, "createdBy": createdBy,
		"creationSource": source, "type": "user_message", "messageId": r.userMessageID,
		"inputIntent": intent, "text": r.text, "attachments": attachments,
	}
}

func (s *Server) dispatchMessage(ctx context.Context, payload json.RawMessage) (any, error) {
	res, after, err := s.dispatchMessageDeferred(ctx, payload)
	if after != nil {
		after()
	}
	return res, err
}

// dispatchMessageDeferred accepts a message and returns what starts its
// run, so that launchThread can answer with the thread as it stood before
// the run's workspace was released.
func (s *Server) dispatchMessageDeferred(ctx context.Context, payload json.RawMessage) (any, func(), error) {
	var cmd messageCommand
	if err := json.Unmarshal(payload, &cmd); err != nil {
		return nil, nil, err
	}
	tc := threadCommand{Type: "message.dispatch", CommandID: cmd.CommandID, ThreadID: cmd.ThreadID}
	claimed, err := s.claimAttachments(cmd.ThreadID, cmd.Attachments)
	if err != nil {
		return nil, nil, dispatchError(tc, err.Error())
	}
	cmd.Attachments = claimed
	var r *runState
	titleRequest := ""
	events, err := s.store.DecideMany(ctx, cmd.CommandID, func(st *store.State) ([]store.Draft, error) {
		t, ok := st.Threads[cmd.ThreadID]
		if !ok {
			return nil, threadNotFound(tc)
		}
		instance, _ := providerInstanceID(t).(string)
		if instance != "codex" && instance != claudeDriver {
			return nil, dispatchError(tc, fmt.Sprintf("yatt-server does not run provider %q yet", instance))
		}
		// A message sent while a run is active waits behind it (RUN-10),
		// whether it asked to queue or to start at once.
		queued := false
		queuePosition := 0
		for _, run := range t.Proj.List("runs") {
			if activeRunStatuses[run.String("status")] {
				queued = true
			}
			if run.String("status") == "queued" {
				pos := int(run.Number("queuePosition"))
				if run.Field("queuePosition") == nil {
					pos = int(run.Number("ordinal"))
				}
				queuePosition = max(queuePosition, pos)
			}
		}
		now := store.Now()
		ordinal := len(t.Proj.List("runs")) + 1
		var pt *store.Entity
		modelSel, changed, err := turnModel(t, cmd.ModelSelection)
		if err != nil {
			return nil, dispatchError(tc, err.Error())
		}
		r, pt = s.newRunState(st, t, ordinal, cmd.MessageID, cmd.Text, now, modelSel)
		r.attachments = parseAttachments(cmd.Attachments)
		if queued && pt == nil {
			return nil, dispatchError(tc, "the active run has no provider thread to queue behind: "+cmd.ThreadID)
		}
		createdBy, source := cmd.CreatedBy, cmd.CreationSource
		attachments := cmd.Attachments
		if len(attachments) == 0 {
			attachments = json.RawMessage("[]")
		}
		cause := "command:" + cmd.CommandID
		if !queued && cmd.DispatchMode != nil && cmd.DispatchMode.Type == "defer_start" {
			r.preparing = true
			r.workspacePrep = cmd.DispatchMode.WorkspaceStrategy
			if len(r.workspacePrep) == 0 {
				r.workspacePrep = json.RawMessage(`{"type":"root"}`)
			}
		}
		var evs []event
		if queued {
			r.queuePosition = queuePosition + 1
		} else {
			ptStatus := "not_loaded"
			if pt != nil {
				ptStatus = pt.String("status")
			}
			evs = append(evs, event{cause: cause, typ: "provider-thread.updated", driver: r.driver, payload: r.providerThread(ptStatus)})
		}
		status := "starting"
		if queued {
			status = "queued"
		} else if r.preparing {
			status = "preparing"
		}
		evs = append(evs,
			event{cause: cause, typ: "run.created", runID: r.ids.run, nodeID: r.ids.root, payload: r.runPayload(status, nil, nil)},
			event{cause: cause, typ: "run-attempt.created", runID: r.ids.run, nodeID: r.ids.root, payload: r.attemptPayload("pending", nil)},
			event{cause: cause, typ: "node.updated", runID: r.ids.run, nodeID: r.ids.root, payload: r.rootNode("pending", nil)},
		)
		if !r.preparing {
			evs = append(evs, event{cause: cause, typ: "checkpoint-scope.created", runID: r.ids.run, nodeID: r.ids.root, payload: r.checkpointScope(now)})
		}
		evs = append(evs,
			event{cause: cause, typ: "message.updated", runID: r.ids.run, nodeID: r.ids.root, payload: map[string]any{
				"createdBy": createdBy, "creationSource": source, "id": cmd.MessageID, "threadId": t.ID,
				"runId": r.ids.run, "nodeId": r.ids.root, "role": "user", "text": cmd.Text,
				"attachments": attachments, "streaming": false, "createdAt": now, "updatedAt": now,
			}},
		)
		if !queued {
			evs = append(evs, event{cause: cause, typ: "turn-item.updated", runID: r.ids.run, nodeID: r.ids.root,
				payload: r.userTurnItem(createdBy, source, "turn_start", attachments, now)})
		}
		if r.preparing {
			evs = append(evs, event{cause: cause, typ: "turn-item.updated", runID: r.ids.run, nodeID: r.ids.root,
				payload: r.preparationItem("running", now)})
		}
		drafts, err := r.drafts(evs...)
		if err != nil {
			return nil, err
		}
		if queued {
			r = nil
		}
		// The thread's first message marks it visited, and a seeded first
		// message starts a title request (spec/behavior/titles.md).
		var meta []store.Draft
		if changed {
			meta = append(meta, store.Draft{Type: store.ThreadMetadataUpdated, Data: store.ThreadMetadata{ThreadID: t.ID, ModelSelection: modelSel, At: now}})
		}
		if !queued && t.LastVisitedAt == nil {
			visited := now
			meta = append(meta, store.Draft{Type: store.ThreadMetadataUpdated, Data: store.ThreadMetadata{ThreadID: t.ID, LastVisitedAt: &visited, At: now}})
		}
		if cmd.TitleSeed != nil && len(t.Proj.List("messages")) == 0 && !titleSetBeforeFirstMessage(t, *cmd.TitleSeed) {
			titleRequest = cmd.TitleRequestID
			if titleRequest == "" {
				titleRequest = cmd.CommandID
			}
			meta = append(meta, store.Draft{Type: store.ThreadMetadataUpdated, Data: store.ThreadMetadata{
				ThreadID: t.ID, Title: cmd.TitleSeed, At: now,
				TitleRegeneration: &store.TitleRegeneration{RequestID: titleRequest, StartedAt: now},
			}})
		}
		drafts = append(meta, drafts...)
		return drafts, nil
	})
	if err != nil && !errors.Is(err, store.ErrDuplicate) {
		return nil, nil, err
	}
	if err == nil && titleRequest != "" {
		go s.generateTitle(cmd.ThreadID, titleRequest, cmd.MessageID)
	}
	var after func()
	if err == nil && r != nil {
		after = func() {
			if r.preparing {
				release := cmd.ReleaseCommandID
				if release == "" {
					release = cmd.CommandID + ":release"
				}
				var strategy workspaceStrategy
				_ = json.Unmarshal(r.workspacePrep, &strategy)
				if strategy.Type == "worktree" {
					launch := strings.TrimSuffix(release, ":release")
					if err := s.prepareWorktree(context.Background(), r, launch, strategy); err != nil {
						s.log.Warn("worktree preparation failed", slog.String("run", r.ids.run), slog.String("error", err.Error()))
						s.runs.failPreparation(r, err)
						return
					}
				}
				if err := s.runs.release(context.Background(), r, release); err != nil {
					s.log.Warn("run release failed", slog.String("run", r.ids.run), slog.String("error", err.Error()))
					return
				}
			}
			s.runs.start(r)
		}
	}
	return map[string]any{"sequence": events[len(events)-1].Sequence}, after, nil
}

// promoteQueued starts the thread's next queued run, if it has one, once
// no run is active (RUN-10).
func (rn *runner) promoteQueued(ctx context.Context, threadID string) error {
	var r *runState
	_, err := rn.srv.store.DecideMany(ctx, "", func(st *store.State) ([]store.Draft, error) {
		t, ok := st.Threads[threadID]
		if !ok {
			return nil, nil
		}
		var next *store.Entity
		position := func(e *store.Entity) int {
			if e.Field("queuePosition") == nil {
				return int(e.Number("ordinal"))
			}
			return int(e.Number("queuePosition"))
		}
		for _, run := range t.Proj.List("runs") {
			switch run.String("status") {
			case "queued":
				if next == nil || position(run) < position(next) {
					next = run
				}
			case "preparing", "starting", "running", "waiting":
				return nil, nil
			}
		}
		if next == nil {
			return nil, nil
		}
		msg := t.Proj.Get("messages", next.String("userMessageId"))
		if msg == nil {
			return nil, fmt.Errorf("queued run %s has no message", next.ID)
		}
		modelSel, _ := json.Marshal(next.Field("modelSelection"))
		r, _ = rn.srv.newRunState(st, t, int(next.Number("ordinal")), msg.ID, msg.String("text"), next.String("requestedAt"), modelSel)
		attachments, _ := json.Marshal(msg.Field("attachments"))
		r.attachments = parseAttachments(attachments)
		now := store.Now()
		// Upstream records the last turn's context usage after the queued
		// run is promoted, so the promotion does not show it yet.
		contextUsage := r.contextUsage
		r.contextUsage = nil
		defer func() { r.contextUsage = contextUsage }()
		return r.drafts(
			event{typ: "provider-thread.updated", payload: r.providerThread("not_loaded")},
			event{typ: "turn-item.updated", runID: r.ids.run, nodeID: r.ids.root,
				payload: r.userTurnItem(msg.String("createdBy"), msg.String("creationSource"), "queued_turn", attachments, now)},
			event{typ: "run.updated", runID: r.ids.run, nodeID: r.ids.root, payload: r.runPayload("starting", nil, nil)},
		)
	})
	if err != nil {
		r = nil
		return err
	}
	if r != nil {
		rn.start(r)
	}
	return nil
}

// --- the run goroutine ----------------------------------------------------------

// runner owns the shared codex app-server process and the active runs.
type runner struct {
	srv          *Server
	mu           sync.Mutex
	client       *codex.Client
	loaded       map[string]bool            // native thread ids loaded in client
	active       map[string]*runState       // by app thread id
	pending      map[string]*pendingRequest // provider requests waiting for the user, by runtime request id
	claudes      map[string]*claudeSession  // running Claude CLIs, by app thread id
	allowedKinds map[string]map[string]bool // native thread -> request kinds accepted for the session
}

func newRunner(s *Server) *runner {
	return &runner{srv: s, loaded: map[string]bool{}, active: map[string]*runState{},
		pending: map[string]*pendingRequest{}, claudes: map[string]*claudeSession{}, allowedKinds: nil}
}

func (rn *runner) waitFor(id string, pr *pendingRequest) {
	rn.mu.Lock()
	defer rn.mu.Unlock()
	rn.pending[id] = pr
}

func (rn *runner) pendingRequest(id string) *pendingRequest {
	rn.mu.Lock()
	defer rn.mu.Unlock()
	return rn.pending[id]
}

func (rn *runner) takePending(id string) *pendingRequest {
	rn.mu.Lock()
	defer rn.mu.Unlock()
	pr := rn.pending[id]
	delete(rn.pending, id)
	return pr
}

// dropPending forgets the requests of a run that ended.
func (rn *runner) dropPending(r *runState) {
	rn.mu.Lock()
	defer rn.mu.Unlock()
	for id, pr := range rn.pending {
		if pr.run == r {
			delete(rn.pending, id)
		}
	}
}

func (rn *runner) allowed(nativeThread, kind string) bool {
	rn.mu.Lock()
	defer rn.mu.Unlock()
	return rn.allowedKinds[nativeThread][kind]
}

func (rn *runner) allow(nativeThread, kind string) {
	rn.mu.Lock()
	defer rn.mu.Unlock()
	if rn.allowedKinds == nil {
		rn.allowedKinds = map[string]map[string]bool{}
	}
	if rn.allowedKinds[nativeThread] == nil {
		rn.allowedKinds[nativeThread] = map[string]bool{}
	}
	rn.allowedKinds[nativeThread][kind] = true
}

func (rn *runner) start(r *runState) {
	rn.mu.Lock()
	rn.active[r.ids.thread] = r
	rn.mu.Unlock()
	go func() {
		if err := rn.run(r); err != nil {
			rn.srv.log.Warn("run failed", slog.String("run", r.ids.run), slog.String("error", err.Error()))
			rn.fail(r, err)
		}
		rn.dropPending(r)
		rn.mu.Lock()
		if rn.active[r.ids.thread] == r {
			delete(rn.active, r.ids.thread)
		}
		rn.mu.Unlock()
		if err := rn.promoteQueued(context.Background(), r.ids.thread); err != nil {
			rn.srv.log.Warn("queued run did not start", slog.String("thread", r.ids.thread), slog.String("error", err.Error()))
		}
	}()
}

// requestStop records a stop request for the thread's active run and
// interrupts its turn. It returns the request's event sequence, or false
// when no run is active.
func (rn *runner) requestStop(ctx context.Context, threadID, commandID string) (int64, bool, error) {
	rn.mu.Lock()
	r := rn.active[threadID]
	rn.mu.Unlock()
	if r == nil {
		return 0, false, nil
	}
	now := store.Now()
	id := "turn-item:run:" + encodeURIComponent(r.ids.run) + ":signal:interrupt-request"
	drafts, err := r.drafts(event{cause: "command:" + commandID, typ: "turn-item.updated", runID: r.ids.run, nodeID: r.ids.root, payload: map[string]any{
		"id": id, "threadId": r.ids.thread, "runId": r.ids.run, "nodeId": r.ids.root,
		"providerThreadId": r.ids.providerThread, "providerTurnId": nilIfEmpty(r.currentTurn()),
		"nativeItemRef": nil, "parentItemId": nil, "ordinal": r.nextItemOrdinal(), "status": "completed",
		"title": "Interrupt requested", "startedAt": now, "completedAt": now, "updatedAt": now,
		"type": "run_interrupt_request", "message": "Stopped by user",
	}})
	if err != nil {
		return 0, true, err
	}
	events, err := rn.srv.store.DecideMany(ctx, commandID, func(*store.State) ([]store.Draft, error) { return drafts, nil })
	if err != nil && !errors.Is(err, store.ErrDuplicate) {
		return 0, true, err
	}
	if err == nil {
		r.mu.Lock()
		r.stopRequest = id
		r.mu.Unlock()
		r.stopOnce.Do(func() { close(r.stop) })
	}
	return events[len(events)-1].Sequence, true, nil
}

func (rn *runner) codexBinary() string {
	if b := os.Getenv("YATT_CODEX_BIN"); b != "" {
		return b
	}
	return "codex"
}

func (rn *runner) ensureClient(ctx context.Context, cwd string) (*codex.Client, error) {
	rn.mu.Lock()
	defer rn.mu.Unlock()
	if rn.client != nil {
		select {
		case <-rn.client.Done():
			rn.client = nil
			rn.loaded = map[string]bool{}
		default:
			return rn.client, nil
		}
	}
	c, err := codex.Start(rn.codexBinary(), cwd, os.Environ(), os.Stderr)
	if err != nil {
		return nil, errors.New(missingBinaryHint("Codex CLI", rn.codexBinary(), err))
	}
	if _, err := c.Initialize(ctx, Version); err != nil {
		c.Close()
		return nil, fmt.Errorf("Codex CLI did not start (%w). Run `codex` in a terminal to check that it works and that you are signed in", err)
	}
	rn.client = c
	return c, nil
}

func (rn *runner) close() {
	rn.closeClaudes()
	rn.mu.Lock()
	c := rn.client
	rn.client = nil
	rn.mu.Unlock()
	if c != nil {
		c.Close()
	}
}

func (rn *runner) run(r *runState) error {
	if r.driver == claudeDriver {
		return rn.runClaude(r)
	}
	ctx := context.Background()
	c, err := rn.ensureClient(ctx, r.cwd)
	if err != nil {
		return err
	}
	sessionCause := "provider-session:" + encodeURIComponent(r.ids.session)
	if r.session == nil {
		now := store.Now()
		session := func() map[string]any {
			return map[string]any{
				"id": r.ids.session, "driver": r.driver, "providerInstanceId": r.instance, "status": "ready",
				"cwd": r.cwd, "model": r.model, "capabilities": codexCapabilities, "extensionStatuses": []any{},
				"createdAt": now, "updatedAt": store.Now(), "lastError": nil,
			}
		}
		if err := r.append(ctx,
			event{cause: sessionCause, typ: "provider-session.attached", driver: r.driver, payload: session()},
			event{cause: sessionCause, typ: "provider-session.updated", driver: r.driver, payload: session()},
		); err != nil {
			return err
		}
	} else if err := r.append(ctx, event{cause: sessionCause, typ: "provider-session.updated", driver: r.driver, payload: r.session.Payload}); err != nil {
		return err
	}
	rn.mu.Lock()
	loaded := r.nativeThread != "" && rn.loaded[r.nativeThread]
	rn.mu.Unlock()
	if !loaded {
		if _, err := c.Call(ctx, "config/read", map[string]any{"cwd": r.cwd, "includeLayers": false}); err != nil {
			return err
		}
		params := map[string]any{
			"cwd": r.cwd, "model": r.model,
			"config": map[string]any{"shell_environment_policy.set.T3CODE_THREAD_ID": r.ids.thread},
		}
		method := "thread/start"
		if r.nativeThread != "" {
			method = "thread/resume"
			params["threadId"] = r.nativeThread
		}
		res, err := c.Call(ctx, method, params)
		if err != nil {
			return err
		}
		var started struct {
			Thread struct {
				ID string `json:"id"`
			} `json:"thread"`
		}
		if err := json.Unmarshal(res, &started); err != nil || started.Thread.ID == "" {
			return fmt.Errorf("codex %s returned no thread id", method)
		}
		r.nativeThread = started.Thread.ID
		rn.mu.Lock()
		rn.loaded[r.nativeThread] = true
		rn.mu.Unlock()
		if method == "thread/start" {
			if _, err := c.Call(ctx, "thread/name/set", map[string]any{"name": r.title, "threadId": r.nativeThread}); err != nil {
				return err
			}
		}
	}
	r.startedAt = store.Now()
	if err := r.append(ctx,
		event{typ: "provider-thread.updated", driver: r.driver, payload: r.providerThread("active")},
		event{typ: "run.updated", runID: r.ids.run, nodeID: r.ids.root, payload: r.runPayload("running", nil, nil)},
		event{typ: "run-attempt.updated", runID: r.ids.run, nodeID: r.ids.root, payload: r.attemptPayload("running", nil)},
		event{typ: "node.updated", runID: r.ids.run, nodeID: r.ids.root, payload: r.rootNode("running", nil)},
	); err != nil {
		return err
	}
	// The scope's first checkpoint is the workspace before the first run.
	if r.nextCkpt == 0 {
		ref := checkpointRef(r.ids.scope, 0)
		info := &checkpointInfo{ordinal: 0, ref: ref, status: "ready", at: store.Now()}
		if ok, err := captureCheckpoint(r.cwd, ref); err != nil || !ok {
			info.status = "missing"
		}
		r.baseline = info
		r.parent = r.ids.checkpoint(0)
		r.nextCkpt = 1
	}
	r.srv.beginWorktreeTurn(r)
	if _, err := c.Call(ctx, "config/read", map[string]any{"cwd": r.cwd, "includeLayers": false}); err != nil {
		return err
	}
	notes, cancel := c.Subscribe()
	defer cancel()
	res, err := c.Call(ctx, "turn/start", rn.turnParams(r))
	if err != nil {
		return err
	}
	var turn struct {
		Turn struct {
			ID string `json:"id"`
		} `json:"turn"`
	}
	if err := json.Unmarshal(res, &turn); err != nil || turn.Turn.ID == "" {
		return errors.New("codex turn/start returned no turn id")
	}
	r.mu.Lock()
	r.turnID = turn.Turn.ID
	r.providerTurn = "provider-turn:provider:codex:native-turn:" + r.turnID
	r.mu.Unlock()
	return rn.follow(ctx, c, r, notes)
}

func (rn *runner) turnParams(r *runState) map[string]any {
	var mode struct {
		RuntimeMode     string
		InteractionMode string
	}
	rn.srv.store.Read(func(st *store.State, _ int64) {
		if t := st.Threads[r.ids.thread]; t != nil {
			mode.RuntimeMode, mode.InteractionMode = t.RuntimeMode, t.InteractionMode
		}
	})
	sandbox := map[string]any{"type": "dangerFullAccess"}
	if mode.RuntimeMode != "full-access" {
		sandbox = map[string]any{"type": "workspaceWrite", "writableRoots": []string{r.cwd}, "networkAccess": false}
	}
	collab := "default"
	if mode.InteractionMode == "plan" {
		collab = "plan"
	}
	return map[string]any{
		"threadId": r.nativeThread, "cwd": r.cwd, "model": r.model,
		"input": rn.turnInput(r),
		"approvalPolicy": map[string]any{"granular": map[string]any{
			"mcp_elicitations": true, "request_permissions": false, "rules": false,
			"sandbox_approval": false, "skill_approval": false,
		}},
		"approvalsReviewer": "user", "sandboxPolicy": sandbox, "summary": "auto",
		"collaborationMode": map[string]any{"mode": collab, "settings": map[string]any{"model": r.model}},
	}
}

// turnInput is the codex input for the run's message: the text with the
// attachments' saved paths, then each image as a data URL.
func (rn *runner) turnInput(r *runState) []any {
	input := []any{map[string]any{"type": "text", "text": rn.srv.textWithAttachmentPaths(r.text, r.attachments)}}
	images, err := rn.srv.agentImages(r.attachments)
	if err != nil {
		rn.srv.log.Warn("attachment images", slog.String("run", r.ids.run), slog.String("error", err.Error()))
	}
	for _, img := range images {
		input = append(input, map[string]any{"type": "image", "url": "data:" + img.mime + ";base64," + img.data})
	}
	return input
}

// agentMessage is an assistant message item being streamed.
// finish records the end of the turn, the run's checkpoint, and the run's
// final status.
func (rn *runner) finish(ctx context.Context, r *runState, turnStatus string) error {
	sessionCause := "provider-session:" + encodeURIComponent(r.ids.session)
	runStatus := "completed"
	switch turnStatus {
	case "interrupted":
		runStatus = "interrupted"
	case "failed":
		runStatus = "failed"
	}
	done := store.Now()
	ended := []event{
		{cause: sessionCause, typ: "provider-turn.updated", runID: r.ids.run, nodeID: r.ids.root, driver: r.driver,
			payload: r.providerTurnPayload(runStatus, done)},
	}
	if r.driver == claudeDriver {
		// Claude reports the provider thread with the turn's end.
		ptStatus := "active"
		if runStatus == "interrupted" {
			ptStatus = "idle"
		}
		ended = append(ended, event{cause: sessionCause, typ: "provider-thread.updated", runID: r.ids.run, nodeID: r.ids.root,
			driver: r.driver, payload: r.providerThread(ptStatus)})
	}
	if runStatus == "failed" {
		message := r.failure
		if message == "" {
			message = "The agent ended the turn with an error."
		}
		ended = append(ended, event{typ: "turn-item.updated", runID: r.ids.run, nodeID: r.ids.root, payload: r.errorItem("provider_error", message, done)})
	}
	ended = append(ended, event{typ: "run-attempt.updated", runID: r.ids.run, nodeID: r.ids.root, payload: r.attemptPayload(runStatus, done)})
	r.mu.Lock()
	request := r.stopRequest
	r.mu.Unlock()
	// A turn the user stopped ends at once (RUN-8); a finished one waits for
	// its checkpoint before it completes.
	interrupted := runStatus == "interrupted"
	if interrupted && request != "" {
		ended = append(ended, event{typ: "turn-item.updated", runID: r.ids.run, nodeID: r.ids.root, payload: map[string]any{
			"id": "turn-item:run:" + encodeURIComponent(r.ids.run) + ":signal:interrupt-result", "threadId": r.ids.thread,
			"runId": r.ids.run, "nodeId": r.ids.root, "providerThreadId": r.ids.providerThread, "providerTurnId": nil,
			"nativeItemRef": nil, "parentItemId": request, "ordinal": r.nextItemOrdinal(), "status": "interrupted",
			"title": "Interrupted", "startedAt": done, "completedAt": done, "updatedAt": done,
			"type": "run_interrupt_result", "message": "Stopped by user",
		}})
	}
	if interrupted {
		ended = append(ended,
			event{typ: "run.updated", runID: r.ids.run, nodeID: r.ids.root, payload: r.runPayload(runStatus, done, nil)},
			event{typ: "node.updated", runID: r.ids.run, nodeID: r.ids.root, payload: r.rootNode(runStatus, done)},
		)
	} else {
		ended = append(ended,
			event{typ: "run.updated", runID: r.ids.run, nodeID: r.ids.root, payload: r.runPayload("waiting", nil, nil)},
			event{typ: "node.updated", runID: r.ids.run, nodeID: r.ids.root, payload: r.rootNode("waiting", nil)},
		)
	}
	ended = append(ended, event{typ: "provider-thread.updated", payload: r.providerThread("idle")})
	if err := r.append(ctx, ended...); err != nil {
		return err
	}
	effect := "command:" + encodeURIComponent("command:effect:checkpoint.capture:"+r.ids.run)
	ordinal := r.nextCkpt
	ref := checkpointRef(r.ids.scope, ordinal)
	status := "ready"
	files := []any{}
	if ok, err := captureCheckpoint(r.cwd, ref); err != nil || !ok {
		status = "missing"
	} else if ordinal > 0 {
		files = checkpointFiles(r.cwd, checkpointRef(r.ids.scope, ordinal-1), ref)
	}
	r.srv.endWorktreeTurn(r)
	at := store.Now()
	if interrupted {
		// The run keeps the time it was interrupted.
		at = done
	}
	ckptID := r.ids.checkpoint(ordinal)
	checkpoint := func(n int, runID any, parent any, appRun any, ref, status, at string, files []any) map[string]any {
		return map[string]any{
			"id": r.ids.checkpoint(n), "threadId": r.ids.thread, "scopeId": r.ids.scope, "runId": runID,
			"nodeId": r.ids.root, "parentCheckpointId": parent, "ordinalWithinScope": n, "appRunOrdinal": appRun,
			"ref": ref, "status": status, "files": files, "capturedAt": at,
		}
	}
	var evs []event
	if b := r.baseline; b != nil {
		evs = append(evs, event{cause: effect, typ: "checkpoint.captured", nodeID: r.ids.root, driver: r.driver,
			payload: checkpoint(0, nil, nil, nil, b.ref, b.status, b.at, []any{})})
	}
	evs = append(evs,
		event{cause: effect, typ: "checkpoint.captured", runID: r.ids.run, nodeID: r.ids.root, driver: r.driver,
			payload: checkpoint(ordinal, r.ids.run, r.parent, r.ids.ordinal, ref, status, at, files)},
		event{cause: effect, typ: "turn-item.updated", runID: r.ids.run, nodeID: r.ids.root, driver: r.driver, payload: map[string]any{
			"id":       itemTurnItemID(r.driver, "checkpoint:"+ckptID),
			"threadId": r.ids.thread, "runId": r.ids.run, "nodeId": r.ids.root,
			"providerThreadId": r.ids.providerThread, "providerTurnId": nil, "nativeItemRef": nil,
			"parentItemId": nil, "ordinal": r.nextItemOrdinal(), "status": "completed", "title": nil,
			"startedAt": at, "completedAt": at, "updatedAt": at, "type": "checkpoint",
			"checkpointId": ckptID, "scopeId": r.ids.scope, "files": files,
		}},
		event{cause: effect, typ: "run.updated", runID: r.ids.run, nodeID: r.ids.root, payload: r.runPayload(runStatus, at, ckptID)},
	)
	if !interrupted {
		evs = append(evs, event{cause: effect, typ: "node.updated", runID: r.ids.run, nodeID: r.ids.root, payload: r.rootNode(runStatus, at)})
	}
	return r.append(ctx, evs...)
}

// fail ends a run that could not run its turn.
func (rn *runner) fail(r *runState, cause error) {
	ctx := context.Background()
	done := store.Now()
	message := "The run failed."
	if cause != nil {
		message = cause.Error()
	}
	_ = r.append(ctx,
		event{typ: "turn-item.updated", runID: r.ids.run, nodeID: r.ids.root, payload: r.errorItem("provider_error", message, done)},
		event{typ: "run-attempt.updated", runID: r.ids.run, nodeID: r.ids.root, payload: r.attemptPayload("failed", done)},
		event{typ: "run.updated", runID: r.ids.run, nodeID: r.ids.root, payload: r.runPayload("failed", done, nil)},
		event{typ: "node.updated", runID: r.ids.run, nodeID: r.ids.root, payload: r.rootNode("failed", done)},
	)
}

// errorItem is the turn item that tells the user why a run failed
// (upstream's `error` turn item).
func (r *runState) errorItem(class, message, at string) map[string]any {
	return map[string]any{
		"id": "turn-item:run:" + encodeURIComponent(r.ids.run) + ":error", "threadId": r.ids.thread,
		"runId": r.ids.run, "nodeId": r.ids.root, "providerThreadId": r.ids.providerThread,
		"providerTurnId": nilIfEmpty(r.currentTurn()), "nativeItemRef": nil, "parentItemId": nil,
		"ordinal": r.nextItemOrdinal(), "status": "failed", "title": "Error",
		"startedAt": at, "completedAt": at, "updatedAt": at, "type": "error",
		"failure": map[string]any{"class": class, "message": message, "code": nil, "retryable": nil},
	}
}

// failPreparation ends a deferred run whose workspace could not be made.
func (rn *runner) failPreparation(r *runState, cause error) {
	done := store.Now()
	item := r.preparationItem("failed", done)
	item["output"], item["exitCode"], item["completedAt"] = cause.Error(), 1, done
	_ = r.append(context.Background(),
		event{typ: "turn-item.updated", runID: r.ids.run, nodeID: r.ids.root, payload: item})
	rn.fail(r, cause)
	if err := rn.promoteQueued(context.Background(), r.ids.thread); err != nil {
		rn.srv.log.Warn("queued run did not start", slog.String("thread", r.ids.thread), slog.String("error", err.Error()))
	}
}

func (r *runState) checkpointScope(at string) map[string]any {
	return map[string]any{
		"id": r.ids.scope, "threadId": r.ids.thread, "runId": r.ids.run, "nodeId": r.ids.root, "parentScopeId": nil,
		"providerThreadId": r.ids.providerThread, "kind": "root_run", "ordinalWithinParent": 0,
		"advancesAppRunCount": true, "cwd": r.cwd, "createdAt": at,
	}
}

const workspacePreparationInput = "Preparing workspace"

// preparationItem is the command_execution item that shows a deferred
// run's workspace preparation (spec/behavior/runs.md RUN-20).
func (r *runState) preparationItem(status, at string) map[string]any {
	m := map[string]any{
		"id":       itemTurnItemID(r.driver, "workspace-preparation:"+r.ids.run),
		"threadId": r.ids.thread, "runId": r.ids.run, "nodeId": r.ids.root,
		"providerThreadId": r.ids.providerThread, "providerTurnId": nil, "nativeItemRef": nil,
		"parentItemId": nil, "status": status, "title": workspacePreparationInput,
		"startedAt": r.requestedAt, "completedAt": nil, "updatedAt": at,
		"type": "command_execution", "input": workspacePreparationInput,
	}
	if status == "running" {
		r.prepOrdinal = r.nextItemOrdinal()
	} else {
		m["title"], m["output"], m["exitCode"], m["completedAt"] = "Workspace ready", "Workspace preparation completed.", 0, at
	}
	m["ordinal"] = r.prepOrdinal
	return m
}

// release ends a deferred run's workspace preparation. With the root
// workspace there is nothing to prepare, so it follows the launch at once.
func (rn *runner) release(ctx context.Context, r *runState, commandID string) error {
	now := store.Now()
	r.preparing = false
	cause := "command:" + commandID
	return r.append(ctx,
		event{cause: cause, typ: "checkpoint-scope.created", runID: r.ids.run, nodeID: r.ids.root, payload: r.checkpointScope(now)},
		event{cause: cause, typ: "node.updated", runID: r.ids.run, nodeID: r.ids.root, payload: r.rootNode("pending", nil)},
		event{cause: cause, typ: "turn-item.updated", runID: r.ids.run, nodeID: r.ids.root, payload: r.preparationItem("completed", now)},
		event{cause: cause, typ: "run.updated", runID: r.ids.run, nodeID: r.ids.root, payload: r.runPayload("starting", nil, nil)},
	)
}
