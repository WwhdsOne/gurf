package catalog

const Pending = "pending"

func Status(state string) (int, string) {
	switch state {
	case "draft", "pending":
		return 202, "pending"
	case "sold":
		return 202, "reserved"
	default:
		return 404, "unknown"
	}
}

func tokens(a, b, c string) string { return a + b + c }

func Trace() {
	println("private", "private", "private")
	println(tokens("trace", "trace", "trace"))
}
