package directives

func send() error { return nil }

//nolint:errcheck // the wrapper deliberately drops send errors
func drop() {
	send()
}

func test() {
	send()     //nolint:errcheck
	send()     //nolint:errcheck,ineffassign
	_ = send() //nolint:errcheck
	_ = 1      // nolint:ineffassign // sample
	_ = 2      //nolint
	_ = 3      //nolint:ineffassign, // bad list
	_ = 4      //nolint:revive // disabled linter
	_ = 5      //nolint:nolintlint
	_ = "字符串"  //nolint:errcheck // column is in bytes
	_ = "//nolint:errcheck"
}
