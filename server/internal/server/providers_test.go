package server

import (
	"context"
	"encoding/json"
	"time"

	"errors"
	"github.com/jadewisemann/yet-another-t3-code/server/internal/store"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestMergePathKeepsCurrentFirst(t *testing.T) {
	sep := string(os.PathListSeparator)
	got := mergePath("/usr/bin"+sep+"/bin", []string{"/opt/homebrew/bin", "/usr/bin", ""}, []string{"/home/u/.local/bin"})
	want := strings.Join([]string{"/usr/bin", "/bin", "/opt/homebrew/bin", "/home/u/.local/bin"}, sep)
	if got != want {
		t.Fatalf("mergePath = %q, want %q", got, want)
	}
}

func TestProbeProviderMissingAndPresent(t *testing.T) {
	t.Setenv("YATT_TEST_BIN", filepath.Join(t.TempDir(), "nope"))
	st := probeProvider("codex", "codex", "Codex CLI", "codex", "", "YATT_TEST_BIN")
	if st.Installed || !strings.Contains(st.Message, "not found") {
		t.Fatalf("missing binary: %+v", st)
	}

	dir := t.TempDir()
	bin := filepath.Join(dir, "fake")
	if err := os.WriteFile(bin, []byte("#!/bin/sh\necho 'fake 1.2.3'\n"), 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("YATT_TEST_BIN", bin)
	st = probeProvider("codex", "codex", "Codex CLI", "codex", "", "YATT_TEST_BIN")
	if !st.Installed || st.Version != "fake 1.2.3" {
		t.Fatalf("present binary: %+v", st)
	}

	broken := filepath.Join(dir, "broken")
	if err := os.WriteFile(broken, []byte("#!/bin/sh\necho 'env: node: No such file or directory' >&2\nexit 127\n"), 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("YATT_TEST_BIN", broken)
	st = probeProvider("codex", "codex", "Codex CLI", "codex", "", "YATT_TEST_BIN")
	if st.Installed || !strings.Contains(st.Message, "node") {
		t.Fatalf("broken binary: %+v", st)
	}
}

func TestMissingBinaryHint(t *testing.T) {
	msg := missingBinaryHint("Codex CLI", "codex", errors.New(`exec: "codex": executable file not found in $PATH`))
	if !strings.Contains(msg, "not installed or not on PATH") {
		t.Fatalf("hint = %q", msg)
	}
}

// A run whose agent CLI is missing ends with an error item that says so,
// instead of failing without a word.
func TestMissingAgentFailsWithErrorItem(t *testing.T) {
	t.Setenv("YATT_CODEX_BIN", filepath.Join(t.TempDir(), "codex"))
	s, err := New(Config{BaseDir: t.TempDir()})
	if err != nil {
		t.Fatal(err)
	}
	ctx := context.Background()
	call := func(f func(context.Context, json.RawMessage) (any, error), cmd map[string]any) {
		t.Helper()
		raw, _ := json.Marshal(cmd)
		if _, err := f(ctx, raw); err != nil {
			t.Fatalf("%v: %v", cmd["type"], err)
		}
	}
	call(s.mutateProject, map[string]any{"type": "project.create", "commandId": "c0", "projectId": "p1",
		"title": "w", "workspaceRoot": t.TempDir()})
	call(s.dispatchCommand, map[string]any{"type": "thread.create", "commandId": "c1", "threadId": "t1", "projectId": "p1",
		"title": "x", "modelSelection": map[string]any{"instanceId": "codex", "model": "m"},
		"runtimeMode": "full-access", "interactionMode": "default", "branch": nil, "worktreePath": nil})
	call(s.dispatchCommand, map[string]any{"type": "message.dispatch", "commandId": "c2", "threadId": "t1",
		"messageId": "m1", "text": "hi", "attachments": []any{}, "dispatchMode": map[string]any{"type": "start_immediately"}})
	deadline := time.Now().Add(5 * time.Second)
	for time.Now().Before(deadline) {
		var msg string
		s.store.Read(func(st *store.State, _ int64) {
			for _, it := range st.Threads["t1"].Proj.List("turnItems") {
				if it.String("type") == "error" {
					msg, _ = it.Field("failure").(map[string]any)["message"].(string)
				}
			}
		})
		if msg != "" {
			if !strings.Contains(msg, "Codex CLI") {
				t.Fatalf("error message %q", msg)
			}
			return
		}
		time.Sleep(50 * time.Millisecond)
	}
	t.Fatal("no error item")
}

func TestReadSignIn(t *testing.T) {
	cases := []struct {
		driver, output string
		succeeded      bool
		want           string // "yes", "no", or "" for unknown
		account        string
	}{
		{"codex", "Logged in using ChatGPT\n", true, "yes", "ChatGPT"},
		{"codex", "Not logged in\n", false, "no", ""},
		{"codex", "error: unrecognized subcommand 'login'\n", false, "", ""},
		{claudeDriver, `{"loggedIn": true, "authMethod": "claude.ai", "email": "a@example.com"}`, true, "yes", "a@example.com"},
		{claudeDriver, `{"loggedIn": false}`, false, "no", ""},
		{claudeDriver, "Unknown command: auth\n", false, "", ""},
	}
	for _, c := range cases {
		got, account := readSignIn(c.driver, c.output, c.succeeded)
		state := ""
		if got != nil && *got {
			state = "yes"
		} else if got != nil {
			state = "no"
		}
		if state != c.want || account != c.account {
			t.Errorf("readSignIn(%s, %q) = %q, %q; want %q, %q", c.driver, c.output, state, account, c.want, c.account)
		}
	}
}

func TestProbeProviderSignedOut(t *testing.T) {
	bin := filepath.Join(t.TempDir(), "codex")
	script := "#!/bin/sh\nif [ \"$1\" = login ]; then echo 'Not logged in'; exit 1; fi\necho 'codex-cli 1.0'\n"
	if err := os.WriteFile(bin, []byte(script), 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("YATT_TEST_BIN", bin)
	st := probeProvider("codex", "codex", "Codex CLI", "codex", "", "YATT_TEST_BIN")
	if !st.Installed || st.SignedIn == nil || *st.SignedIn || !strings.Contains(st.Message, "codex login") {
		t.Fatalf("signed-out codex: %+v", st)
	}
}

// A message can move its thread to another model of the same provider
// (EXT-11), and is refused a model of another provider.
func TestMessageChangesModel(t *testing.T) {
	t.Setenv("YATT_CODEX_BIN", filepath.Join(t.TempDir(), "codex"))
	s, err := New(Config{BaseDir: t.TempDir()})
	if err != nil {
		t.Fatal(err)
	}
	ctx := context.Background()
	call := func(cmd map[string]any) error {
		raw, _ := json.Marshal(cmd)
		f := s.dispatchCommand
		if cmd["type"] == "project.create" {
			f = s.mutateProject
		}
		_, err := f(ctx, raw)
		return err
	}
	must := func(cmd map[string]any) {
		t.Helper()
		if err := call(cmd); err != nil {
			t.Fatalf("%v: %v", cmd["type"], err)
		}
	}
	must(map[string]any{"type": "project.create", "commandId": "c0", "projectId": "p1", "title": "w", "workspaceRoot": t.TempDir()})
	must(map[string]any{"type": "thread.create", "commandId": "c1", "threadId": "t1", "projectId": "p1",
		"title": "x", "modelSelection": map[string]any{"instanceId": "codex", "model": "a"},
		"runtimeMode": "full-access", "interactionMode": "default", "branch": nil, "worktreePath": nil})
	if err := call(map[string]any{"type": "message.dispatch", "commandId": "c2", "threadId": "t1", "messageId": "m1", "text": "hi",
		"modelSelection": map[string]any{"instanceId": claudeDriver, "model": "opus"}}); err == nil {
		t.Fatal("another provider's model was accepted")
	}
	must(map[string]any{"type": "message.dispatch", "commandId": "c3", "threadId": "t1", "messageId": "m2", "text": "hi",
		"modelSelection": map[string]any{"instanceId": "codex", "model": "b"}})
	var model string
	s.store.Read(func(st *store.State, _ int64) {
		var sel struct{ Model string }
		_ = json.Unmarshal(st.Threads["t1"].ModelSelection, &sel)
		model = sel.Model
	})
	if model != "b" {
		t.Fatalf("thread model = %q", model)
	}
}
