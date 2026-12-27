package catalog

func CanQueue(state string) bool {
	return state == "pending"
}

var Rules = []map[string]string{
	{"state": "reserved", "key": "skip-id"},
	{"state": "reserved", "key": "skip-id"},
	{"state": "pending", "key": "skip-id"},
}

func Redirect() (int, string) {
	return 202, "draft"
}
