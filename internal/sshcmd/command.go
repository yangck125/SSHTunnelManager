package sshcmd

import (
	"fmt"
	"strconv"
	"strings"
	"unicode"
)

// ForwardKind describes the direction of an SSH port forward.
type ForwardKind string

const (
	ForwardLocal   ForwardKind = "local"
	ForwardRemote  ForwardKind = "remote"
	ForwardDynamic ForwardKind = "dynamic"
)

// Forward represents a single parsed -L, -R, or -D forwarding rule.
type Forward struct {
	Kind        ForwardKind `json:"kind"`
	Flag        rune        `json:"flag"` // 'L', 'R', 'D'
	BindAddress string      `json:"bindAddress,omitempty"`
	ListenPort  int         `json:"listenPort"`
	TargetHost  string      `json:"targetHost,omitempty"`
	TargetPort  int         `json:"targetPort,omitempty"`
	RawSpec     string      `json:"rawSpec"`
}

// Option represents a parsed SSH option argument.
type Option struct {
	Flag  string `json:"flag"`            // e.g. "-p", "-o", "-i", "-N"
	Value string `json:"value,omitempty"` // option argument if any
}

// Configuration parses a -o Key=Value or Key Value option into its normalized key and value.
func (o Option) Configuration() (key, value string, ok bool) {
	if o.Flag != "-o" {
		return "", "", false
	}
	raw := strings.TrimSpace(o.Value)
	if raw == "" {
		return "", "", false
	}
	if idx := strings.IndexAny(raw, "= \t"); idx > 0 {
		k := strings.TrimSpace(raw[:idx])
		v := strings.TrimSpace(raw[idx+1:])
		if k != "" && v != "" {
			return strings.ToLower(k), v, true
		}
	}
	return "", "", false
}

// CommandError is a user-facing validation error in Chinese matching the original app's clarity.
type CommandError struct {
	Message string
}

func (e *CommandError) Error() string {
	return e.Message
}

func cmdErr(msg string) error {
	return &CommandError{Message: msg}
}

// SSHCommand is the validated, structured representation of a tunnel's ssh command.
type SSHCommand struct {
	Destination   string    `json:"destination"`
	UserArguments []string  `json:"userArguments"`
	Options       []Option  `json:"options"`
	Forwards      []Forward `json:"forwards"`
	RemoteCount   int       `json:"remoteCount"`
}

// Boolean flags supported directly by OpenSSH without an argument.
const boolFlags = "1246AaCgKkNnTqxXvYy"

// Flags that require a following argument.
const valueFlags = "BbcDEeFIiJLlmOopQRSWw"

// Flags forbidden because the app directly manages foreground tunnels.
var forbiddenFlags = map[rune]bool{
	'f': true, // background after auth
	'M': true, // ControlMaster
	'O': true, // Control command
	'S': true, // ControlPath
	'W': true, // stdio forwarding
	'G': true, // print config and exit
	'V': true, // print version and exit
}

var forbiddenOptions = map[string]bool{
	"forkafterauthentication": true,
	"controlmaster":           true,
	"controlpath":             true,
	"controlpersist":          true,
	"remotecommand":           true,
	"localcommand":            true,
	"permitlocalcommand":      true,
}

// Parse validates and parses a user-provided SSH command string.
func Parse(raw string) (*SSHCommand, error) {
	if strings.ContainsRune(raw, 0) {
		return nil, cmdErr("命令不能包含空字符。")
	}
	trimmed := strings.TrimSpace(raw)
	if trimmed == "" {
		return nil, cmdErr("命令必须以 ssh 开头。")
	}

	tokens, err := Tokenize(trimmed)
	if err != nil {
		return nil, err
	}
	if len(tokens) == 0 {
		return nil, cmdErr("命令必须以 ssh 开头。")
	}

	head := strings.ToLower(tokens[0])
	if head != "ssh" && head != "ssh.exe" {
		return nil, cmdErr("命令必须以 ssh 开头。")
	}

	var (
		destination string
		options     []Option
		forwards    []Forward
		userArgs    []string
		endOfOpts   bool
	)

	args := tokens[1:]
	for i := 0; i < len(args); i++ {
		tok := args[i]

		if !endOfOpts && tok == "--" {
			endOfOpts = true
			continue
		}

		if !endOfOpts && strings.HasPrefix(tok, "-") {
			if tok == "-" {
				return nil, cmdErr("不支持单独的 -。")
			}
			if strings.HasPrefix(tok, "--") {
				return nil, cmdErr("不支持 SSH 参数 " + tok + "。")
			}

			cluster := []rune(tok[1:])
			for j := 0; j < len(cluster); j++ {
				ch := cluster[j]
				if forbiddenFlags[ch] {
					return nil, cmdErr(fmt.Sprintf("不支持 SSH 参数 -%c：应用需要直接管理前台 SSH 隧道，不支持后台运行、远程命令或复用控制命令。", ch))
				}

				if strings.ContainsRune(boolFlags, ch) {
					opt := Option{Flag: "-" + string(ch)}
					options = append(options, opt)
					userArgs = append(userArgs, opt.Flag)
					continue
				}

				if strings.ContainsRune(valueFlags, ch) {
					var val string
					if j+1 < len(cluster) {
						val = string(cluster[j+1:])
					} else {
						if i+1 >= len(args) {
							return nil, cmdErr(fmt.Sprintf("-%c 缺少参数。", ch))
						}
						i++
						val = args[i]
					}
					if strings.TrimSpace(val) == "" {
						return nil, cmdErr(fmt.Sprintf("-%c 的参数不能为空。", ch))
					}

					opt := Option{Flag: "-" + string(ch), Value: val}
					if err := validateOption(opt, &forwards); err != nil {
						return nil, err
					}
					options = append(options, opt)
					userArgs = append(userArgs, opt.Flag, opt.Value)
					break
				}

				return nil, cmdErr(fmt.Sprintf("不支持 SSH 参数 -%c。", ch))
			}
			continue
		}

		if destination == "" {
			destination = tok
		} else {
			return nil, cmdErr("只支持一个 SSH 目标；请移除远程命令或 shell 运算符。")
		}
	}

	if destination == "" {
		return nil, cmdErr("请填写 SSH 目标，例如 user@server 或 ~/.ssh/config 中的别名。")
	}
	if len(forwards) == 0 {
		return nil, cmdErr("请在命令中添加端口，例如 -L 8080:localhost:80 或 -D 1080。")
	}

	// Check duplicate local listening ports (-L and -D).
	seenLocal := make(map[string]bool)
	remoteCount := 0
	for _, fw := range forwards {
		if fw.Kind == ForwardRemote {
			remoteCount++
			continue
		}
		bindKey := strings.ToLower(strings.TrimSpace(fw.BindAddress))
		if bindKey == "" || bindKey == "localhost" || bindKey == "127.0.0.1" {
			bindKey = "127.0.0.1"
		}
		key := fmt.Sprintf("%s:%d", bindKey, fw.ListenPort)
		anyKey := fmt.Sprintf("*:%d", fw.ListenPort)
		if seenLocal[key] || seenLocal[anyKey] || (bindKey == "*" && hasPortPrefix(seenLocal, fw.ListenPort)) {
			return nil, cmdErr("同一命令重复使用了本地端口。")
		}
		seenLocal[key] = true
	}

	return &SSHCommand{
		Destination:   destination,
		UserArguments: userArgs,
		Options:       options,
		Forwards:      forwards,
		RemoteCount:   remoteCount,
	}, nil
}

func hasPortPrefix(seen map[string]bool, port int) bool {
	suffix := fmt.Sprintf(":%d", port)
	for k := range seen {
		if strings.HasSuffix(k, suffix) {
			return true
		}
	}
	return false
}

func validateOption(opt Option, forwards *[]Forward) error {
	switch opt.Flag {
	case "-p":
		if _, err := parsePort(opt.Value); err != nil {
			return err
		}
	case "-L":
		fw, err := ParseForwardSpec('L', opt.Value)
		if err != nil {
			return err
		}
		*forwards = append(*forwards, fw)
	case "-R":
		fw, err := ParseForwardSpec('R', opt.Value)
		if err != nil {
			return err
		}
		*forwards = append(*forwards, fw)
	case "-D":
		fw, err := ParseForwardSpec('D', opt.Value)
		if err != nil {
			return err
		}
		*forwards = append(*forwards, fw)
	case "-o":
		k, v, ok := opt.Configuration()
		if !ok {
			return cmdErr("-o 需要选项名和取值，例如 -o AddressFamily=inet。")
		}
		if forbiddenOptions[k] {
			return cmdErr(fmt.Sprintf("不支持 -o %s：应用需要直接管理前台 SSH 隧道，不支持后台运行、远程命令或复用控制命令。", k))
		}
		switch k {
		case "localforward":
			spec := normalizeConfigForwardSpec(v)
			fw, err := ParseForwardSpec('L', spec)
			if err != nil {
				return err
			}
			*forwards = append(*forwards, fw)
		case "remoteforward":
			spec := normalizeConfigForwardSpec(v)
			fw, err := ParseForwardSpec('R', spec)
			if err != nil {
				return err
			}
			*forwards = append(*forwards, fw)
		case "dynamicforward":
			fw, err := ParseForwardSpec('D', strings.TrimSpace(v))
			if err != nil {
				return err
			}
			*forwards = append(*forwards, fw)
		case "port":
			if _, err := parsePort(v); err != nil {
				return err
			}
		}
	}
	return nil
}

// normalizeConfigForwardSpec converts OpenSSH "-o LocalForward=8080 localhost:80" into "8080:localhost:80".
func normalizeConfigForwardSpec(v string) string {
	fields := strings.Fields(v)
	if len(fields) == 2 {
		return fields[0] + ":" + fields[1]
	}
	return strings.TrimSpace(v)
}

// ParseForwardSpec parses a -L, -R, or -D argument into a Forward struct.
func ParseForwardSpec(flag rune, spec string) (Forward, error) {
	spec = strings.TrimSpace(spec)
	if spec == "" {
		return Forward{}, cmdErr(fmt.Sprintf("-%c 的参数不能为空。", flag))
	}

	parts, err := splitForwardSpec(spec)
	if err != nil {
		return Forward{}, err
	}

	if flag == 'D' {
		switch len(parts) {
		case 1:
			port, err := parsePort(parts[0])
			if err != nil {
				return Forward{}, err
			}
			return Forward{
				Kind:       ForwardDynamic,
				Flag:       'D',
				ListenPort: port,
				RawSpec:    spec,
			}, nil
		case 2:
			port, err := parsePort(parts[1])
			if err != nil {
				return Forward{}, err
			}
			return Forward{
				Kind:        ForwardDynamic,
				Flag:        'D',
				BindAddress: parts[0],
				ListenPort:  port,
				RawSpec:     spec,
			}, nil
		default:
			return Forward{}, cmdErr("请使用 TCP 端口格式：[绑定地址:]端口。")
		}
	}

	kind := ForwardLocal
	if flag == 'R' {
		kind = ForwardRemote
	}

	var bindAddr, listenStr, targetHost, targetPortStr string
	switch len(parts) {
	case 3:
		listenStr, targetHost, targetPortStr = parts[0], parts[1], parts[2]
	case 4:
		bindAddr, listenStr, targetHost, targetPortStr = parts[0], parts[1], parts[2], parts[3]
	default:
		return Forward{}, cmdErr("请使用 TCP 端口格式：[绑定地址:]端口:目标主机:目标端口。")
	}

	listenPort, err := parsePort(listenStr)
	if err != nil {
		return Forward{}, err
	}
	targetHost = strings.TrimSpace(targetHost)
	if targetHost == "" {
		return Forward{}, cmdErr("转发目标主机不能为空。")
	}
	targetPort, err := parsePort(targetPortStr)
	if err != nil {
		return Forward{}, err
	}

	return Forward{
		Kind:        kind,
		Flag:        flag,
		BindAddress: bindAddr,
		ListenPort:  listenPort,
		TargetHost:  targetHost,
		TargetPort:  targetPort,
		RawSpec:     spec,
	}, nil
}

// splitForwardSpec splits an OpenSSH forward spec on colons while preserving bracketed IPv6 addresses like [::1].
func splitForwardSpec(spec string) ([]string, error) {
	var parts []string
	var cur strings.Builder
	inBracket := false

	for i := 0; i < len(spec); i++ {
		ch := spec[i]
		switch ch {
		case '[':
			if inBracket {
				return nil, cmdErr("IPv6 地址格式无效。")
			}
			inBracket = true
			cur.WriteByte(ch)
		case ']':
			if !inBracket {
				return nil, cmdErr("IPv6 地址缺少左方括号。")
			}
			inBracket = false
			cur.WriteByte(ch)
		case ':':
			if inBracket {
				cur.WriteByte(ch)
			} else {
				parts = append(parts, cur.String())
				cur.Reset()
			}
		default:
			cur.WriteByte(ch)
		}
	}

	if inBracket {
		return nil, cmdErr("IPv6 地址缺少右方括号。")
	}
	parts = append(parts, cur.String())
	return parts, nil
}

func parsePort(s string) (int, error) {
	s = strings.TrimSpace(s)
	if s == "" {
		return 0, cmdErr("无法识别端口：" + s)
	}
	for _, r := range s {
		if r < '0' || r > '9' {
			return 0, cmdErr("无法识别端口：" + s)
		}
	}
	p, err := strconv.Atoi(s)
	if err != nil || p < 1 || p > 65535 {
		return 0, cmdErr("端口必须在 1–65535 之间：" + s)
	}
	return p, nil
}

// Tokenize splits an SSH command into shell-like tokens while rejecting shell operators
// and preserving Windows file paths like C:\Users\name\.ssh\id_ed25519.
func Tokenize(input string) ([]string, error) {
	var tokens []string
	var cur strings.Builder
	inSingle := false
	inDouble := false
	hasToken := false

	runes := []rune(input)
	for i := 0; i < len(runes); i++ {
		ch := runes[i]

		if inSingle {
			if ch == '\'' {
				inSingle = false
			} else {
				cur.WriteRune(ch)
			}
			continue
		}

		if inDouble {
			if ch == '"' {
				inDouble = false
				continue
			}
			if ch == '\\' {
				if i+1 >= len(runes) {
					return nil, cmdErr("命令中的引号或反斜杠没有结束。")
				}
				next := runes[i+1]
				// Only unescape quote or escaped backslash before quote so Windows paths stay intact.
				if next == '"' || next == '\\' {
					if next == '"' {
						cur.WriteRune('"')
						i++
						continue
					}
					if next == '\\' && i+2 < len(runes) && runes[i+2] == '"' {
						cur.WriteRune('\\')
						i++
						continue
					}
				}
				cur.WriteRune('\\')
				continue
			}
			cur.WriteRune(ch)
			continue
		}

		// Outside quotes: reject shell control/redirection/substitution operators.
		switch ch {
		case '|', ';', '&', '>', '<', '`', '\n', '\r':
			return nil, cmdErr("请输入 SSH 命令本身，不要加 shell 运算符。")
		case '$':
			if i+1 < len(runes) && runes[i+1] == '(' {
				return nil, cmdErr("请输入 SSH 命令本身，不要加 shell 运算符。")
			}
		}

		if unicode.IsSpace(ch) {
			if hasToken {
				tokens = append(tokens, cur.String())
				cur.Reset()
				hasToken = false
			}
			continue
		}

		hasToken = true
		switch ch {
		case '\'':
			inSingle = true
		case '"':
			inDouble = true
		case '\\':
			if i+1 >= len(runes) {
				return nil, cmdErr("命令中的引号或反斜杠没有结束。")
			}
			next := runes[i+1]
			// If escaping whitespace or quote, consume backslash; otherwise keep Windows path separator.
			if unicode.IsSpace(next) || next == '"' || next == '\'' {
				cur.WriteRune(next)
				i++
			} else {
				cur.WriteRune(ch)
			}
		default:
			cur.WriteRune(ch)
		}
	}

	if inSingle || inDouble {
		return nil, cmdErr("命令中的引号或反斜杠没有结束。")
	}
	if hasToken {
		tokens = append(tokens, cur.String())
	}
	return tokens, nil
}

// ExecutionArgs builds the exact argument slice passed to ssh.exe so tunnels run
// non-interactively in the foreground with deterministic readiness logs.
func (c *SSHCommand) ExecutionArgs() []string {
	// Track whether user explicitly specified tunable keepalive/timeout options.
	hasKeepAliveInterval := false
	hasKeepAliveCountMax := false
	hasConnectTimeout := false
	hasNoCmd := false

	for _, opt := range c.Options {
		if opt.Flag == "-N" {
			hasNoCmd = true
		}
		if k, _, ok := opt.Configuration(); ok {
			switch k {
			case "serveraliveinterval":
				hasKeepAliveInterval = true
			case "serveralivecountmax":
				hasKeepAliveCountMax = true
			case "connecttimeout":
				hasConnectTimeout = true
			}
		}
	}

	// OpenSSH uses first-match semantics for -o options.
	// Mandatory lifecycle guards come first.
	args := []string{
		"-o", "BatchMode=yes",
		"-o", "RequestTTY=no",
		"-o", "ForkAfterAuthentication=no",
		"-o", "SessionType=none",
		"-o", "RemoteCommand=none",
		"-o", "ControlMaster=no",
		"-o", "ControlPath=none",
		"-o", "ControlPersist=no",
		"-o", "ExitOnForwardFailure=yes",
		"-o", "ClearAllForwardings=no",
		"-o", "ConnectionAttempts=1",
		"-o", "PermitLocalCommand=no",
		"-o", "LogLevel=DEBUG1",
	}

	if !hasNoCmd {
		args = append(args, "-N")
	}

	// Append user arguments next so user keepalive/timeout overrides win over our fallback defaults.
	args = append(args, c.UserArguments...)

	// Append fallback defaults only when user did not supply them.
	if !hasKeepAliveInterval {
		args = append(args, "-o", "ServerAliveInterval=10")
	}
	if !hasKeepAliveCountMax {
		args = append(args, "-o", "ServerAliveCountMax=3")
	}
	if !hasConnectTimeout {
		args = append(args, "-o", "ConnectTimeout=10")
	}

	args = append(args, "--", c.Destination)
	return args
}

// LoginCheckCommand generates a safe interactive login test command without port forwards
// so users can verify server reachability, confirm host fingerprints, or test SSH keys
// even while existing tunnels are already running.
func (c *SSHCommand) LoginCheckCommand() string {
	parts := []string{
		"ssh",
		"-o", "ClearAllForwardings=yes",
		"-o", "SessionType=default",
		"-o", "BatchMode=no",
		"-o", "RequestTTY=auto",
	}

	for _, opt := range c.Options {
		switch opt.Flag {
		case "-L", "-R", "-D", "-N", "-T", "-n":
			continue
		case "-o":
			if k, _, ok := opt.Configuration(); ok {
				switch k {
				case "localforward", "remoteforward", "dynamicforward",
					"clearallforwardings", "sessiontype", "batchmode", "requesttty", "exitonforwardfailure":
					continue
				}
			}
			parts = append(parts, "-o", QuoteArg(opt.Value))
		default:
			if opt.Value != "" {
				parts = append(parts, opt.Flag, QuoteArg(opt.Value))
			} else {
				parts = append(parts, opt.Flag)
			}
		}
	}

	parts = append(parts, QuoteArg(c.Destination))
	return strings.Join(parts, " ")
}

// QuoteArg quotes an argument cleanly if it contains spaces or special characters.
func QuoteArg(arg string) string {
	if arg == "" {
		return `""`
	}
	const safeChars = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_./:@%+=,-\\"
	safe := true
	for _, r := range arg {
		if !strings.ContainsRune(safeChars, r) {
			safe = false
			break
		}
	}
	if safe {
		return arg
	}
	return `"` + strings.ReplaceAll(arg, `"`, `\"`) + `"`
}
