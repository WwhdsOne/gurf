package callbackstate

import "golang.org/x/crypto/ssh"

var total int

func Global(cfg *ssh.ServerConfig) {
	cfg.PublicKeyCallback = func() { total++ }
}
func Outer(cfg *ssh.ServerConfig, count int) {
	cfg.PublicKeyCallback = func() { count += 1 }
}
func Unused(cfg *ssh.ServerConfig, count int) {
	cfg.PublicKeyCallback = func() { count := 0; count++ }
}
func Suppressed(cfg *ssh.ServerConfig, count int) {
	cfg.PublicKeyCallback = func() { count++ } // #nosec G408
}
func Multiple(count int) {
	cfg := new(ssh.ServerConfig)
	cfg.PublicKeyCallback = func() { count++; count++ }
}
func Pointer(cfg *ssh.ServerConfig, count *int) {
	cfg.PublicKeyCallback = func() { *count = 2 }
}
func Slice(cfg *ssh.ServerConfig, row []int) {
	cfg.PublicKeyCallback = func() { row[2]++ }
}
func Tuple(cfg *ssh.ServerConfig, first, second int) {
	cfg.PublicKeyCallback = func() { first, second = second, first }
}
func LocalAlias(count int) {
	cfg := ssh.ServerConfig{}
	alias := &cfg
	update := func() { count++ }
	alias.PublicKeyCallback = update
}
func Reassigned(cfg *ssh.ServerConfig, count int) {
	update := func() { count++ }
	update = func() {}
	cfg.PublicKeyCallback = update
}
func Nested(cfg *ssh.ServerConfig, count int) {
	cfg.PublicKeyCallback = func() { inner := func() { count++ }; _ = inner }
}

func Late(cfg *ssh.ServerConfig, count int) {
	var change func()
	change = func() { count++ }
	cfg.PublicKeyCallback = change
}
func Wrapped(cfg *ssh.ServerConfig, row *struct{ N int }) {
	cfg.PublicKeyCallback = func() { (*row).N++ }
}
func Factory(cfg *ssh.ServerConfig, count int) {
	makeAction := func() func() { count++; return func() {} }
	cfg.PublicKeyCallback = makeAction()
}
func Shadow(cfg *ssh.ServerConfig, count int) {
	change := func() { count++ }
	{
		change := func() {}
		cfg.PublicKeyCallback = change
	}
	cfg.PublicKeyCallback = change
}
func AssignAlias(cfg *ssh.ServerConfig, count int) {
	change := func() { count++ }
	action := change
	cfg.PublicKeyCallback = action
}
func PointerReceiver(cfg *ssh.ServerConfig, count int) {
	(*cfg).PublicKeyCallback = func() { count++ }
}
