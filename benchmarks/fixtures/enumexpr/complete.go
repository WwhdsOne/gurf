package access

type ActionFor[V any] = Permission
type Selectable interface{ Permission | Feature }
type Filter Selectable

func ThroughAlias(p ActionFor[int]) {
	switch p {
	case ActionFor[int](Read), Write, Share, Editor, Admin, Audit:
	}
}

func CoversAll[T Filter](flag T) {
	switch flag {
	case T(Preview), T(Write), T(Publish), T(Editor), T(All), T(Sign):
	}
}

func Narrow[T interface {
	Permission | Feature
	~uint64
}](flag T) {
	_ = map[T]bool{
		T(View):   true,
		T(Change): true,
		T(Share):  true,
		T(Both):   true,
		T(All):    true,
		T(Sign):   true,
	}
}
