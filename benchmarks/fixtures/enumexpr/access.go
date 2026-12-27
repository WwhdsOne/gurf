package access

// Aliases and masks may refer to later declarations in a sibling file.
const (
	Preview = Read
	Editor  = Permission(base | uint64(Write))
	Admin   = Permission(^uint64(0))
)

func Allowed(p Permission) bool {
	switch p {
	case Read, Write:
		return true
	}
	return false
}

var names = map[Permission]string{
	Preview: "read",
	Editor:  "edit",
	Admin:   "all",
}

func Combined[T interface {
	~uint64
	Permission | Feature
}](flag T) {
	switch flag {
	case T(Preview), T(Feature(Write)), T(Admin):
	}
}

func Complete(p Permission) {
	switch p {
	case Read, Write, Share, Editor, Admin, Audit:
	}
}

func Describe(s Label) {
	switch s {
	case Public:
	}
}

func Visible(c Code) {
	switch c {
	case Active:
	}
}
