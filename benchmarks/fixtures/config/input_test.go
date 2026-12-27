package check
import "os"
func SkipTest() {
    os.Remove("test")
}
