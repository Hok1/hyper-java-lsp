$ErrorActionPreference='Stop'
$sha='dcaa93b3150352e5044708d7211b5bed0af4509f'
$dir=(Resolve-Path target/real).Path
$repo=Join-Path $dir 'mall.git'
$api='mall-admin/src/main/java/com/macro/mall/service/PmsBrandService.java'
$controller='mall-admin/src/main/java/com/macro/mall/controller/PmsBrandController.java'
$cli=(Resolve-Path target/release/hyper-java-lsp.exe).Path
$rows=foreach($name in 'base','shift','base'){
    $root=Join-Path $dir "wt-$name"
    if(!(Test-Path $root)){
        git -C $repo -c core.hooksPath=NUL worktree add --detach --no-checkout $root $sha
        if($LASTEXITCODE){throw 'worktree failed'}
        git -C $root -c core.hooksPath=NUL -c core.autocrlf=false restore --worktree --source=$sha -- '*.java' '*.xml'
        if($LASTEXITCODE){throw 'checkout failed'}
    }
    if((git -C $root rev-parse HEAD) -ne $sha){throw 'unexpected commit'}
    $file=Join-Path $root $api
    $expected=17
    if($name -eq 'shift'){
        $expected=22
        $original=[IO.File]::ReadAllText((Join-Path $dir "wt-base/$api"))
        $modified=("`n"*5)+$original
        if([IO.File]::ReadAllText($file) -ceq $original){
            if((Get-Item $file).LinkType){throw 'link'}
            [IO.File]::WriteAllText($file,$modified)
        }
        if([IO.File]::ReadAllText($file) -cne $modified){throw 'unexpected fixture'}
    }
    $source=Join-Path $root $controller
    $query=(Get-Content docs/fixtures.json -Raw|ConvertFrom-Json).request
    $query.document.uri=([uri]$source).AbsoluteUri
    $query.position.line=31
    $query.position.character=([IO.File]::ReadAllLines($source)[31]).IndexOf('listAllBrand')
    $query.workspaceId=$name
    $query | ConvertTo-Json -Depth 8 | Set-Content -Encoding utf8 target/real/worktree-request.json
    $a=& $cli query --root $root --request target/real/worktree-request.json --json | ConvertFrom-Json
    $i=$a.items[0]
    if($LASTEXITCODE -or $a.status -ne 'ok' -or $a.items.Count -ne 1 -or $i.uri -ne ([uri]$file).AbsoluteUri -or $i.range.start.line+1 -ne $expected -or $i.confidence -ne 'exact'){throw 'wrong worktree target'}
    [ordered]@{root=$name;file=$api;line=$expected;confidence=$i.confidence}
}
[ordered]@{project=$sha;commit=(git rev-parse HEAD);rows=$rows} | ConvertTo-Json -Depth 6 | Set-Content -Encoding utf8 docs/worktrees.json
