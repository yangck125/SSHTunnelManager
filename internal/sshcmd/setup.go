package sshcmd

import (
	"fmt"
	"net"
	"net/url"
	"strconv"
	"strings"
)

// TunnelSetup represents the Simple Mode form state that converts bidirectionally with SSHCommand.
type TunnelSetup struct {
	Kind               ForwardKind `json:"kind"` // local, remote, dynamic
	Destination        string      `json:"destination"`
	SSHPort            string      `json:"sshPort"`
	ListenPort         string      `json:"listenPort"`
	TargetHost         string      `json:"targetHost"`
	TargetPort         string      `json:"targetPort"`
	BindAddress        string      `json:"bindAddress,omitempty"`
	PreservedArguments []string    `json:"preservedArguments,omitempty"`
}

// DefaultSetup returns sensible defaults for creating a new tunnel in Simple Mode.
func DefaultSetup() TunnelSetup {
	return TunnelSetup{
		Kind:       ForwardLocal,
		TargetHost: "localhost",
	}
}

// SetupFromCommand attempts to represent an existing SSH command in Simple Mode.
// If the command uses multiple forwards, multiple SSH ports, or custom bind addresses,
// it returns an explanation message indicating Manual Mode should be used.
func SetupFromCommand(raw string) (*TunnelSetup, string, error) {
	parsed, err := Parse(raw)
	if err != nil {
		return nil, "", err
	}

	if len(parsed.Forwards) != 1 {
		return nil, "这条命令包含多个转发，请在手动命令中编辑。", nil
	}

	fw := parsed.Forwards[0]
	if fw.BindAddress != "" && fw.BindAddress != "127.0.0.1" && fw.BindAddress != "localhost" {
		return nil, "这条命令指定了监听地址，请在手动命令中编辑。", nil
	}

	var sshPort string
	portOptionCount := 0
	var preserved []string

	for _, opt := range parsed.Options {
		switch opt.Flag {
		case "-L", "-R", "-D", "-N":
			continue
		case "-p":
			portOptionCount++
			sshPort = opt.Value
		case "-o":
			if k, v, ok := opt.Configuration(); ok {
				switch k {
				case "localforward", "remoteforward", "dynamicforward":
					return nil, "这种转发需要在手动命令中编辑。", nil
				case "port":
					portOptionCount++
					sshPort = v
					continue
				}
			}
			preserved = append(preserved, "-o", opt.Value)
		default:
			if opt.Value != "" {
				preserved = append(preserved, opt.Flag, opt.Value)
			} else {
				preserved = append(preserved, opt.Flag)
			}
		}
	}

	if portOptionCount > 1 {
		return nil, "这条命令有多个 SSH 端口选项，请在手动命令中编辑。", nil
	}

	setup := &TunnelSetup{
		Kind:               fw.Kind,
		Destination:        parsed.Destination,
		SSHPort:            sshPort,
		ListenPort:         fmt.Sprintf("%d", fw.ListenPort),
		TargetHost:         fw.TargetHost,
		BindAddress:        fw.BindAddress,
		PreservedArguments: preserved,
	}
	if fw.TargetPort > 0 {
		setup.TargetPort = fmt.Sprintf("%d", fw.TargetPort)
	}
	if setup.Kind != ForwardDynamic && setup.TargetHost == "" {
		setup.TargetHost = "localhost"
	}

	return setup, "", nil
}

// ValidateAndBuild validates Simple Mode fields and generates a canonical SSH command string.
func (s TunnelSetup) ValidateAndBuild() (string, error) {
	dest := strings.TrimSpace(s.Destination)
	if dest == "" {
		return "", cmdErr("填写 SSH 目标，例如 user@server，或 SSH 配置中的别名。")
	}
	if strings.ContainsAny(dest, " \t\r\n;|&><`") {
		return "", cmdErr("SSH 目标不能包含空格或 shell 运算符。")
	}

	sshPortStr := strings.TrimSpace(s.SSHPort)
	if sshPortStr != "" {
		if _, err := parsePort(sshPortStr); err != nil {
			return "", cmdErr("SSH 端口需要填写 1–65535 之间的数字。")
		}
	}

	listenPort, err := parsePort(strings.TrimSpace(s.ListenPort))
	if err != nil {
		return "", cmdErr("需要填写 1–65535 之间的数字。")
	}

	var forwardFlag, forwardSpec string
	switch s.Kind {
	case ForwardLocal, ForwardRemote:
		host, err := validateServiceHost(s.TargetHost)
		if err != nil {
			return "", err
		}
		targetPort, err := parsePort(strings.TrimSpace(s.TargetPort))
		if err != nil {
			return "", cmdErr("服务端口需要填写 1–65535 之间的数字。")
		}
		if s.Kind == ForwardLocal {
			forwardFlag = "-L"
		} else {
			forwardFlag = "-R"
		}
		if s.BindAddress != "" {
			forwardSpec = fmt.Sprintf("%s:%d:%s:%d", s.BindAddress, listenPort, host, targetPort)
		} else {
			forwardSpec = fmt.Sprintf("%d:%s:%d", listenPort, host, targetPort)
		}
	case ForwardDynamic:
		forwardFlag = "-D"
		if s.BindAddress != "" {
			forwardSpec = fmt.Sprintf("%s:%d", s.BindAddress, listenPort)
		} else {
			forwardSpec = fmt.Sprintf("%d", listenPort)
		}
	default:
		return "", cmdErr("请选择有效的隧道类型。")
	}

	parts := []string{"ssh", "-N"}
	if sshPortStr != "" {
		parts = append(parts, "-p", sshPortStr)
	}
	parts = append(parts, forwardFlag, forwardSpec)
	for _, arg := range s.PreservedArguments {
		parts = append(parts, QuoteArg(arg))
	}
	parts = append(parts, QuoteArg(dest))

	cmdStr := strings.Join(parts, " ")
	if _, err := Parse(cmdStr); err != nil {
		return "", err
	}
	return cmdStr, nil
}

func validateServiceHost(raw string) (string, error) {
	host := strings.TrimSpace(raw)
	if host == "" {
		return "", cmdErr("请填写完整的服务地址。")
	}
	if strings.Contains(host, "://") || strings.ContainsAny(host, "/? ") {
		return "", cmdErr("服务地址只填主机名或 IP，例如 localhost，不要填网址或端口。")
	}
	if strings.HasPrefix(host, "[") {
		if !strings.HasSuffix(host, "]") || len(host) < 3 {
			return "", cmdErr("服务端口请填在端口栏；IPv6 地址需填写完整。")
		}
		return host, nil
	}
	if strings.Count(host, ":") == 1 {
		return "", cmdErr("服务端口请填在端口栏；IPv6 地址需填写完整。")
	}
	if strings.Count(host, ":") > 1 {
		return "[" + host + "]", nil
	}
	return host, nil
}

// Summary provides UI-friendly structured metadata about a parsed command.
type Summary struct {
	Valid             bool        `json:"valid"`
	Error             string      `json:"error,omitempty"`
	Destination       string      `json:"destination,omitempty"`
	KindLabel         string      `json:"kindLabel,omitempty"` // 本地 / 远程 / SOCKS5 / 多转发
	PrimaryKind       ForwardKind `json:"primaryKind,omitempty"`
	RouteText         string      `json:"routeText,omitempty"`
	RouteDetail       string      `json:"routeDetail,omitempty"`
	EndpointCopy      string      `json:"endpointCopy,omitempty"` // e.g. localhost:8080 or 127.0.0.1:1080
	ForwardCount      int         `json:"forwardCount"`
	Forwards          []Forward   `json:"forwards,omitempty"`
	LoginCheckCommand string      `json:"loginCheckCommand,omitempty"`
}

// Summarize parses a command and builds structured UI summary metadata.
func Summarize(command string) Summary {
	parsed, err := Parse(command)
	if err != nil {
		return Summary{
			Valid: false,
			Error: err.Error(),
		}
	}

	s := Summary{
		Valid:             true,
		Destination:       parsed.Destination,
		ForwardCount:      len(parsed.Forwards),
		Forwards:          parsed.Forwards,
		LoginCheckCommand: parsed.LoginCheckCommand(),
	}

	first := parsed.Forwards[0]
	s.PrimaryKind = first.Kind

	if len(parsed.Forwards) > 1 {
		s.KindLabel = fmt.Sprintf("多转发 (%d)", len(parsed.Forwards))
	} else {
		switch first.Kind {
		case ForwardLocal:
			s.KindLabel = "本地转发"
		case ForwardRemote:
			s.KindLabel = "远程转发"
		case ForwardDynamic:
			s.KindLabel = "SOCKS5"
		}
	}

	host := parsed.Destination
	if strings.HasPrefix(host, "ssh://") {
		if address, err := url.Parse(host); err == nil && address.Hostname() != "" {
			host = address.Hostname()
		}
	} else if _, hostname, found := strings.Cut(host, "@"); found {
		host = hostname
	}
	details := []string{"SSH 主机：" + parsed.Destination}
	for index, forward := range parsed.Forwards {
		route, endpoint, detail := describeForward(forward, host)
		if index == 0 {
			s.RouteText, s.EndpointCopy = route, endpoint
		}
		details = append(details, detail)
	}
	s.RouteDetail = strings.Join(details, "\n")

	if len(parsed.Forwards) > 1 {
		s.RouteText = fmt.Sprintf("%s 等 %d 项", s.RouteText, len(parsed.Forwards))
	}

	return s
}

func describeForward(forward Forward, sshHost string) (route, endpoint, detail string) {
	bind := forward.BindAddress
	if bind == "" {
		switch {
		case strings.HasPrefix(forward.RawSpec, ":"):
			bind = "*"
		case forward.Kind == ForwardDynamic:
			bind = "127.0.0.1"
		default:
			bind = "localhost"
		}
	}
	join := func(host string, port int) string {
		return net.JoinHostPort(strings.Trim(host, "[]"), strconv.Itoa(port))
	}
	isLoopback := func(host string) bool {
		return strings.EqualFold(strings.TrimSuffix(host, "."), "localhost") || net.ParseIP(strings.Trim(host, "[]")).IsLoopback()
	}
	endpoint = join(bind, forward.ListenPort)
	if forward.Kind == ForwardDynamic {
		return "SOCKS5 " + endpoint + " · via " + sshHost, endpoint, "本机 SOCKS5 监听 " + endpoint
	}
	target := join(forward.TargetHost, forward.TargetPort)
	if forward.Kind == ForwardRemote {
		listener := sshHost + " 上的 " + endpoint
		if isLoopback(bind) {
			listener = join(sshHost, forward.ListenPort)
		}
		return listener + " → " + target, endpoint, "SSH 服务器监听 " + endpoint + " → 本机侧目标 " + target
	}
	detail = "本机监听 " + endpoint + " → SSH 服务器侧目标 " + target
	if isLoopback(forward.TargetHost) {
		return endpoint + " → " + join(sshHost, forward.TargetPort), endpoint, detail
	}
	return endpoint + " → " + target + " · via " + sshHost, endpoint, detail
}
