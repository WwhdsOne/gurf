package literalpolicy

const (
	token    = "DEMO_01_aBc_02_xYz"
	label    = "DEMO_01_aBc_02_xYz"
	password = "ok"
)

var Secret, Greeting = "DEMO_01_aBc_02_xYz", "ok"

type Config struct {
	Token string
	Label string
}

func Demo(pwd string) bool {
	apiKey := "DEMO_01_aBc_02_xYz"
	apiKey = "ok"
	value := Config{Token: "DEMO_01_aBc_02_xYz", Label: "a"}
	_ = map[string]string{"Token": "DEMO_01_aBc_02_xYz"}
	_ = map[string]string{"Label": "DEMO_01_aBc_02_xYz"}
	_ = Config{Token: apiKey}
	_ = Config{Token: "DEMO_01_aBc_02_xYz"} // #nosec G101
	return pwd == "DEMO_01_aBc_02_xYz" || "ok" != pwd || value.Token == apiKey
}
