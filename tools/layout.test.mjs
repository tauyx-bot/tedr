import { test } from 'node:test';
import assert from 'node:assert/strict';
import { layout } from './suite.mjs';

function desktop() {
  const box = (id,x,y,width,height) => ({id,x,y,width,height,visible:true});
  return {width:1920,height:1182,scale:1,theme:'light',nodes:[
    box('nav',0,0,264,1080),box('main',264,0,1656,1080),
    box('header',264,0,1656,56),box('composer',652,980,880,24),
    box('machine:a',10,100,240,40),{...box('session:a:t',10,160,240,40),selected:true},
    box('composer-card',632,974,920,45),
  ]};
}

test('desktop checks reject clipping, wrong viewport, overlap and off-center input',()=>{
  const tree=desktop();
  assert.equal(layout(tree).width,1920);
  assert.throws(()=>layout({...tree,width:1709.33}),/1920/);
  tree.nodes[5].y=110;
  assert.throws(()=>layout(tree),/overlap/);
  tree.nodes[5].y=160;
  tree.nodes[6].x+=10;
  assert.throws(()=>layout(tree),/center/);
  tree.nodes[0].clipped=true;
  assert.throws(()=>layout(tree),/clipped/);
});
