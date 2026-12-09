// sqlx::migrate!는 컴파일할 때 migrations/를 바이너리에 넣는다. SQL만 바뀌어도 다시 빌드되게 한다.
fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
