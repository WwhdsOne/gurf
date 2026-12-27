package callbackstate

import opt "golang.org/x/crypto/ssh"

func Counter() {
	var count int
	cfg := &opt.ServerConfig{}
	cfg.PublicKeyCallback = func() { count++ }
}
func ByValue() opt.ServerConfig {
	count := 0
	_ = count
	return opt.ServerConfig{PublicKeyCallback: func() { count = 1 }}
}
func Own() {
	var cfg opt.ServerConfig
	cfg.PublicKeyCallback = func() { count := 0; count++ }
}
func Read(count int) {
	var cfg opt.ServerConfig
	cfg.PublicKeyCallback = func() { println(count) }
}
func Indirect() {
	count := 0
	update := func() { count++ }
	var cfg opt.ServerConfig
	cfg.PublicKeyCallback = update
}
func LocalMap() {
	seen := map[int]bool{}
	var cfg opt.ServerConfig
	cfg.PublicKeyCallback = func() { seen[1] = true }
}
func Record() {
	var row struct{ N int }
	var cfg opt.ServerConfig
	cfg.PublicKeyCallback = func() { row.N++ }
}
func Unrelated() {
	count := 0
	var cfg struct{ PublicKeyCallback func() }
	cfg.PublicKeyCallback = func() { count++ }
}
