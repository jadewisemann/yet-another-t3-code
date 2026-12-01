package server

import (
	"bytes"
	"context"
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
	"time"
)

// --- the login shell's PATH --------------------------------------------------

// An app opened from Finder or the Dock gets launchd's PATH
// (/usr/bin:/bin:/usr/sbin:/sbin), which has none of the places Homebrew,
// npm, or the Claude Code installer put `codex` and `claude`. Upstream asks
// the login shell for its PATH; so does yatt-server, at start.

const pathMarker = "__YATT_PATH__"

// loginShellPath is the PATH an interactive login shell sets up, or "" when
// the shell does not answer within the timeout.
func loginShellPath(timeout time.Duration) string {
	shell := os.Getenv("SHELL")
	if shell == "" {
		if runtime.GOOS == "darwin" {
			shell = "/bin/zsh"
		} else {
			shell = "/bin/sh"
		}
	}
	ctx, cancel := context.WithTimeout(context.Background(), timeout)
	defer cancel()
	// Interactive so that ~/.zshrc and ~/.bashrc run too: nvm, volta, and
	// many installers add themselves there.
	cmd := exec.CommandContext(ctx, shell, "-ilc", `printf '%s%s%s' "`+pathMarker+`" "$PATH" "`+pathMarker+`"`)
	cmd.Stdin = nil
	cmd.Stderr = nil
	out, err := cmd.Output()
	if err != nil && len(out) == 0 {
		return ""
	}
	parts := strings.Split(string(out), pathMarker)
	if len(parts) < 3 {
		return ""
	}
	return strings.TrimSpace(parts[1])
}

// wellKnownBinDirs are where the agent CLIs usually land, in case the login
// shell does not answer or does not mention them.
func wellKnownBinDirs() []string {
	home, _ := os.UserHomeDir()
	dirs := []string{"/opt/homebrew/bin", "/usr/local/bin"}
	if home != "" {
		dirs = append(dirs,
			filepath.Join(home, ".local", "bin"),
			filepath.Join(home, ".claude", "local"),
			filepath.Join(home, ".npm-global", "bin"),
			filepath.Join(home, ".bun", "bin"),
			filepath.Join(home, ".volta", "bin"),
			filepath.Join(home, ".cargo", "bin"),
		)
	}
	return dirs
}

// mergePath keeps the entries of current first, then adds the entries of each
// extra list that it does not have yet. Empty entries are dropped.
func mergePath(current string, extra ...[]string) string {
	seen := map[string]bool{}
	var out []string
	add := func(dir string) {
		dir = strings.TrimSpace(dir)
		if dir == "" || seen[dir] {
			return
		}
		seen[dir] = true
		out = append(out, dir)
	}
	for _, dir := range filepath.SplitList(current) {
		add(dir)
	}
	for _, list := range extra {
		for _, dir := range list {
			add(dir)
		}
	}
	return strings.Join(out, string(os.PathListSeparator))
}

// AdoptLoginShellPath extends this process's PATH with the login shell's PATH
// and the well-known install folders of the agent CLIs, so the agents, `gh`,
// `git`, and the terminal's commands are found when the app was opened from
// Finder. Entries already on PATH keep their place and win. It returns the
// new PATH. YATT_SKIP_LOGIN_PATH=1 turns it off.
func AdoptLoginShellPath() string {
	if runtime.GOOS == "windows" || os.Getenv("YATT_SKIP_LOGIN_PATH") == "1" {
		return os.Getenv("PATH")
	}
	login := filepath.SplitList(loginShellPath(5 * time.Second))
	var existing []string
	for _, dir := range wellKnownBinDirs() {
		if info, err := os.Stat(dir); err == nil && info.IsDir() {
			existing = append(existing, dir)
		}
	}
	path := mergePath(os.Getenv("PATH"), login, existing)
	_ = os.Setenv("PATH", path)
	return path
}

// --- yatt.getProviders -------------------------------------------------------

// providerStatus says whether an agent CLI can run on this machine.
type providerStatus struct {
	InstanceID string `json:"instanceId"`
	Driver     string `json:"driver"`
	Label      string `json:"label"`
	Command    string `json:"command"`
	Installed  bool   `json:"installed"`
	BinaryPath string `json:"binaryPath,omitempty"`
	Version    string `json:"version,omitempty"`
	// Message explains a provider that is not installed or did not answer,
	// with what to do about it.
	Message    string `json:"message,omitempty"`
	InstallURL string `json:"installUrl"`
	// InstallCommand and LoginCommand are what to run in a terminal to
	// install the CLI and to sign in to it.
	InstallCommand string `json:"installCommand"`
	LoginCommand   string `json:"loginCommand"`
	// SignedIn is whether the CLI has an account to run with, or null when
	// the CLI did not say.
	SignedIn *bool `json:"signedIn"`
	// Account describes the sign-in, such as the method or the email.
	Account string `json:"account,omitempty"`
}

// resolveBinary finds the executable an agent runs: an absolute override as
// is, else a lookup on PATH. It returns "" when nothing is found.
func resolveBinary(name string) string {
	if filepath.IsAbs(name) {
		if info, err := os.Stat(name); err == nil && !info.IsDir() {
			return name
		}
		return ""
	}
	if p, err := exec.LookPath(name); err == nil {
		return p
	}
	return ""
}

// setupCommands are the install and sign-in commands shown for each driver.
var setupCommands = map[string][2]string{
	"codex":      {"npm install -g @openai/codex", "codex login"},
	claudeDriver: {"npm install -g @anthropic-ai/claude-code", "claude"},
}

func probeProvider(instance, driver, label, command, installURL, envVar string) providerStatus {
	st := providerStatus{InstanceID: instance, Driver: driver, Label: label, Command: command, InstallURL: installURL}
	st.InstallCommand, st.LoginCommand = setupCommands[driver][0], setupCommands[driver][1]
	if b := os.Getenv(envVar); b != "" {
		command = b
		st.Command = b
	}
	path := resolveBinary(command)
	if path == "" {
		st.Message = "`" + command + "` was not found on PATH. Install " + label + " and sign in, then check again."
		return st
	}
	st.BinaryPath = path
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, path, "--version")
	var out bytes.Buffer
	cmd.Stdout, cmd.Stderr = &out, &out
	err := cmd.Run()
	text := strings.TrimSpace(out.String())
	if err != nil {
		// Found but does not run: most often a Node script with no `node` on PATH.
		detail := text
		if detail == "" {
			detail = err.Error()
		}
		if i := strings.IndexByte(detail, '\n'); i >= 0 {
			detail = detail[:i]
		}
		st.Message = path + " did not run: " + detail
		return st
	}
	st.Installed = true
	if i := strings.IndexByte(text, '\n'); i >= 0 {
		text = text[:i]
	}
	st.Version = text
	st.SignedIn, st.Account = signInStatus(driver, path)
	if st.SignedIn != nil && !*st.SignedIn {
		st.Message = "Not signed in. Run `" + st.LoginCommand + "` in a terminal and sign in, then check again."
	}
	return st
}

// signInStatus asks an agent CLI whether it has an account to run with:
// `codex login status` for Codex and `claude auth status` for Claude Code.
// It returns nil when the CLI gives no answer it can read, so an older CLI
// without the command is not reported as signed out.
func signInStatus(driver, path string) (*bool, string) {
	args := []string{"login", "status"}
	if driver == claudeDriver {
		args = []string{"auth", "status"}
	}
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, path, args...)
	cmd.Stdin = nil
	var out bytes.Buffer
	cmd.Stdout, cmd.Stderr = &out, &out
	err := cmd.Run()
	if ctx.Err() != nil {
		return nil, ""
	}
	return readSignIn(driver, out.String(), err == nil)
}

// readSignIn reads the output of a sign-in status command.
func readSignIn(driver, output string, succeeded bool) (*bool, string) {
	yes, no := true, false
	text := strings.TrimSpace(output)
	var status struct {
		LoggedIn   *bool  `json:"loggedIn"`
		Email      string `json:"email"`
		AuthMethod string `json:"authMethod"`
	}
	if json.Unmarshal([]byte(text), &status) == nil && status.LoggedIn != nil {
		account := status.Email
		if account == "" {
			account = status.AuthMethod
		}
		return status.LoggedIn, account
	}
	lower := strings.ToLower(text)
	if strings.Contains(lower, "not logged in") || strings.Contains(lower, "not signed in") {
		return &no, ""
	}
	// `codex login status` exits 0 and prints how it is logged in.
	if driver == "codex" && succeeded && strings.Contains(lower, "logged in") {
		if i := strings.IndexByte(text, '\n'); i >= 0 {
			text = text[:i]
		}
		return &yes, strings.TrimPrefix(text, "Logged in using ")
	}
	return nil, ""
}

// detectProviders checks both agent CLIs at once.
func detectProviders() []providerStatus {
	out := make([]providerStatus, 2)
	var wg sync.WaitGroup
	wg.Add(2)
	go func() {
		defer wg.Done()
		out[0] = probeProvider("codex", "codex", "Codex CLI", "codex", "https://github.com/openai/codex", "YATT_CODEX_BIN")
	}()
	go func() {
		defer wg.Done()
		out[1] = probeProvider(claudeDriver, claudeDriver, "Claude Code", "claude", "https://docs.anthropic.com/en/docs/claude-code/setup", "YATT_CLAUDE_BIN")
	}()
	wg.Wait()
	return out
}

// getProviders answers yatt.getProviders (spec/behavior/yatt-extensions.md
// EXT-8) with whether each agent CLI is installed and runs.
func (s *Server) getProviders(ctx context.Context, payload json.RawMessage) (any, error) {
	return map[string]any{"providers": detectProviders(), "path": os.Getenv("PATH")}, nil
}

// missingBinaryHint turns an exec failure to start an agent CLI into a
// sentence the user can act on.
func missingBinaryHint(label, command string, err error) string {
	if err == nil {
		return ""
	}
	msg := err.Error()
	if strings.Contains(msg, "executable file not found") || strings.Contains(msg, "no such file or directory") {
		return label + " (`" + command + "`) is not installed or not on PATH. Install it, sign in, and send the message again."
	}
	return msg
}
